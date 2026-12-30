//! `yonk init --agent` end to end through the binary: the receipt is JSON on
//! stdout, a second run changes nothing, and the printed undo command works.

use std::path::{Path, PathBuf};
use std::process::Command;

/// `PATH` with the built `yonk` first: `yonk setup` and `yonk init` refuse
/// without one.
fn path_with_built_yonk() -> std::ffi::OsString {
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_yonk"))
        .parent()
        .unwrap();
    let system = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&system)))
        .unwrap()
}

fn yonk(dir: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env("PATH", path_with_built_yonk())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("../gitconfig"))
        .output()
        .expect("run yonk");
    assert!(
        out.status.success(),
        "yonk {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("receipt is JSON")
}

#[test]
fn init_agent_receipt_rerun_and_undo() {
    let base: PathBuf = std::env::temp_dir().join(format!("yonk-init-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("repo");
    std::fs::create_dir_all(repo.join(".claude")).unwrap();
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(ok.success());

    let dry = yonk(&repo, &["init", "--agent", "--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert!(!repo.join(".mcp.json").exists(), "dry run wrote a file");

    let first = yonk(&repo, &["init", "--agent"]);
    assert_eq!(first["changed"], true);
    assert_eq!(first["harnesses"][0]["name"], "claude-code");
    assert!(repo.join(".claude/hooks/yonk-radar.py").is_file());
    let second = yonk(&repo, &["init", "--agent"]);
    assert_eq!(second["changed"], false, "{second:#}");

    let undo = first["undo"].as_str().unwrap().to_owned();
    let args: Vec<&str> = undo.split_whitespace().skip(1).collect();
    assert_eq!(args[..3], ["init", "--agent", "--undo"]);
    let undone = yonk(&repo, &args);
    assert_eq!(undone["changed"], true);
    assert!(!repo.join(".mcp.json").exists());
    assert!(!repo.join(".claude/settings.json").exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gemini_undo_keeps_the_hook_script_while_the_settings_may_run_it() {
    const SCRIPT: &str = ".gemini/hooks/yonk-radar.py";
    const SETTINGS: &str = ".gemini/settings.json";
    let hook = r#"{"hooks": [{"type": "command", "command": "python3 .gemini/hooks/yonk-radar.py"}]}"#;
    // (case, the settings after install: `None` keeps them, `Some(None)`
    // removes the file; whether undo keeps the script)
    type Edit<'a> = Option<Option<&'a dyn Fn(String) -> String>>;
    let commented = |s: String| format!("// mine\n{s}");
    let not_object = |_: String| "[]".to_owned();
    let other_event = |s: String| {
        s.replacen(
            "\"BeforeTool\"",
            &format!("\"AfterTool\": [{hook}], \"BeforeTool\""),
            1,
        )
    };
    let cases: [(&str, Edit, bool); 6] = [
        ("installed", None, false),
        ("no-settings", Some(None), false),
        ("comments", Some(Some(&commented)), true),
        ("not-object", Some(Some(&not_object)), true),
        ("other-event", Some(Some(&other_event)), true),
        ("unreadable", Some(Some(&commented)), true),
    ];
    for (case, edit, kept) in cases {
        let base = std::env::temp_dir().join(format!(
            "yonk-init-gemini-{case}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let ok = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(ok.success());
        yonk(&repo, &["init", "--harness", "gemini-cli"]);
        let settings = repo.join(SETTINGS);
        if let Some(edit) = edit {
            match edit {
                None => std::fs::remove_file(&settings).unwrap(),
                Some(edit) => {
                    let text = std::fs::read_to_string(&settings).unwrap();
                    std::fs::write(&settings, edit(text)).unwrap();
                }
            }
        }
        // A directory in the file's place cannot be read, even by root.
        if case == "unreadable" {
            std::fs::remove_file(&settings).unwrap();
            std::fs::create_dir(&settings).unwrap();
        }

        let args = ["init", "--undo", "--harness", "gemini-cli"];
        let dry = yonk(&repo, &[&args[..], &["--dry-run"]].concat());
        assert!(repo.join(SCRIPT).is_file(), "{case}: dry run removed it");
        let real = yonk(&repo, &args);
        assert_eq!(dry["changes"], real["changes"], "{case}");
        assert_eq!(dry["skipped"], real["skipped"], "{case}");

        assert_eq!(repo.join(SCRIPT).is_file(), kept, "{case}: {real:#}");
        let why = real["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["what"] == "hook")
            .map(|s| s["reason"].as_str().unwrap().to_owned());
        assert_eq!(why.is_some(), kept, "{case}: {real:#}");
        if let Some(why) = why {
            assert!(why.starts_with(&format!("kept {SCRIPT}: {SETTINGS} ")), "{why}");
            assert!(why.contains("By hand: remove"), "{why}");
        }
        if case == "installed" {
            assert!(!settings.exists(), "{case}: {real:#}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn undo_keeps_each_hook_script_while_a_settings_file_may_run_it() {
    // (harness, folder, settings file, personal settings file)
    let harnesses = [
        (
            "claude-code",
            ".claude",
            "settings.json",
            Some("settings.local.json"),
        ),
        ("codex", ".codex", "hooks.json", None),
        ("cursor", ".cursor", "hooks.json", None),
    ];
    // What happens to a settings file after install, and which of the two
    // scripts (radar, heads-up) undo must keep.
    let cases = [
        ("installed", false, false),
        ("no-settings", false, false),
        ("comments", true, true),
        ("not-object", true, true),
        ("other-event", true, false),
        ("unreadable", true, true),
        ("local-hook", true, false),
        ("local-comments", true, true),
        ("local-plain", false, false),
    ];
    for (harness, folder, file, local) in harnesses {
        for (case, radar_kept, headsup_kept) in cases {
            if case.starts_with("local-") && local.is_none() {
                continue;
            }
            let name = format!("{harness}/{case}");
            let base = std::env::temp_dir().join(format!(
                "yonk-init-undo-{harness}-{case}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            let repo = base.join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            let ok = Command::new("git")
                .args(["init", "-q"])
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(ok.success());
            yonk(&repo, &["init", "--harness", harness]);

            let radar = format!("{folder}/hooks/yonk-radar.py");
            let headsup = format!("{folder}/hooks/yonk-headsup.py");
            let edited = match local {
                Some(local) if case.starts_with("local-") => format!("{folder}/{local}"),
                _ => format!("{folder}/{file}"),
            };
            let path = repo.join(&edited);
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            // A radar hook of the user's own, on an event init does not use.
            let own_hook = |text: &str| {
                let command = serde_json::json!({ "command": format!("python3 {radar}") });
                let entry = if harness == "cursor" {
                    command
                } else {
                    serde_json::json!({ "hooks": [command] })
                };
                let mut settings: serde_json::Value = serde_json::from_str(text).unwrap();
                settings["hooks"]["Stop"] = serde_json::json!([entry]);
                settings.to_string()
            };
            match case {
                "no-settings" => std::fs::remove_file(&path).unwrap(),
                "comments" => std::fs::write(&path, format!("// mine\n{text}")).unwrap(),
                "not-object" => std::fs::write(&path, "[]").unwrap(),
                "other-event" => std::fs::write(&path, own_hook(&text)).unwrap(),
                // A directory in the file's place cannot be read, even by root.
                "unreadable" => {
                    std::fs::remove_file(&path).unwrap();
                    std::fs::create_dir(&path).unwrap();
                }
                "local-hook" => std::fs::write(&path, own_hook("{}")).unwrap(),
                "local-comments" => std::fs::write(&path, "// mine\n{}").unwrap(),
                "local-plain" => std::fs::write(&path, r#"{"model": "x"}"#).unwrap(),
                _ => {}
            }

            let args = ["init", "--undo", "--harness", harness];
            let dry = yonk(&repo, &[&args[..], &["--dry-run"]].concat());
            assert!(repo.join(&radar).is_file(), "{name}: dry run removed it");
            assert!(repo.join(&headsup).is_file(), "{name}: dry run removed it");
            let real = yonk(&repo, &args);
            assert_eq!(dry["changes"], real["changes"], "{name}");
            assert_eq!(dry["skipped"], real["skipped"], "{name}");

            for (script, kept) in [(&radar, radar_kept), (&headsup, headsup_kept)] {
                assert_eq!(repo.join(script).is_file(), kept, "{name}: {real:#}");
                let why = real["skipped"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|s| s["reason"].as_str())
                    .find(|r| r.starts_with(&format!("kept {script}: ")));
                assert_eq!(why.is_some(), kept, "{name}: {real:#}");
                if let Some(why) = why {
                    assert!(why.contains(&format!("{script}: {edited} ")), "{why}");
                    assert!(why.contains("By hand: remove"), "{why}");
                }
            }
            if case == "installed" {
                assert!(!repo.join(folder).join("hooks").exists(), "{name}");
                assert!(!path.exists(), "{name}: {real:#}");
                if harness == "codex" {
                    assert!(!repo.join(folder).exists(), "{name}: {real:#}");
                }
            }
            let _ = std::fs::remove_dir_all(&base);
        }
    }
}
