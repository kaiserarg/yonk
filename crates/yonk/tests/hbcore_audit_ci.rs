//! yonk-04p5: the brew-audit workflow runs `brew audit --new --strict` on the
//! draft homebrew-core formula (packaging/homebrew-core/yonk.rb) through
//! packaging/homebrew-core/audit.sh. Homebrew isn't installed here, so the
//! script runs against a stand-in `brew` that records its arguments. `--new`
//! implies `--online` in Homebrew, so while the sha256 is the all-zeros
//! placeholder (no release tarball yet) the script must skip the source URL
//! audit (`--except=urls`) and say so; with a real sha256 it runs in full.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../src/test_support.rs"]
mod test_support;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The lines of job `name` in a workflow, up to the next top-level job.
fn job<'a>(wf: &'a str, name: &str) -> &'a str {
    let head = format!("\n  {name}:\n");
    let start = wf.find(&head).unwrap_or_else(|| panic!("no job `{name}`")) + 1;
    let rest = &wf[start..];
    let end = rest
        .match_indices('\n')
        .map(|(i, _)| i + 1)
        .find(|&i| {
            let b = rest.as_bytes();
            i + 2 < b.len() && b[i] == b' ' && b[i + 1] == b' ' && b[i + 2].is_ascii_alphabetic()
        })
        .unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn brew_audit_workflow_audits_the_homebrew_core_formula() {
    let wf = read(".github/workflows/brew-audit.yml");
    for needle in [
        "      - packaging/homebrew-core/**\n",
        "branches: [main, \"agent/**\"]",
    ] {
        assert!(wf.contains(needle), "brew-audit.yml lacks `{needle}`");
    }
    let core = job(&wf, "homebrew-core");
    for needle in [
        "uses: Homebrew/actions/setup-homebrew@",
        "run: sh packaging/homebrew-core/audit.sh",
        "HOMEBREW_NO_AUTO_UPDATE",
    ] {
        assert!(
            core.contains(needle),
            "homebrew-core job lacks `{needle}`:\n{core}"
        );
    }
    // The existing tap audit job is still there.
    assert!(job(&wf, "audit").contains("packaging/homebrew/audit-formula.sh"));
    // Both audit scripts trust their temp tap (newer Homebrew refuses
    // formulae from an untrusted tap).
    assert!(read("packaging/homebrew/audit-formula.sh").contains("\"$brew\" trust \"$tap\""));
    // brew detects the version from the releases/download/v<version>/ URLs;
    // `brew audit --strict` flags an explicit `version` stanza as redundant.
    assert!(
        !read("packaging/homebrew/yonk.rb.in")
            .lines()
            .any(|l| l.trim_start().starts_with("version ")),
        "yonk.rb.in has a redundant `version` stanza"
    );
}

#[test]
fn audit_script_runs_new_strict_and_skips_urls_only_for_the_placeholder() {
    let script = read("packaging/homebrew-core/audit.sh");
    assert!(script.contains("set -- --new --strict\n"));
    assert!(script.contains("\"$brew\" audit \"$@\" --formula \"$tap/yonk\""));
    // --except=urls is added only inside the placeholder branch.
    let branch = script
        .find("if grep -q '^  sha256 \"0\\{64\\}\"$'")
        .expect("placeholder check");
    let fi = branch
        + script[branch..]
            .find("\nfi\n")
            .expect("end of placeholder branch");
    let except = script
        .find("set -- \"$@\" --except=urls")
        .expect("audit.sh skips the urls audit");
    assert!(
        branch < except && except < fi,
        "--except=urls outside the placeholder branch"
    );
    assert!(
        !script
            .lines()
            .any(|l| !l.trim_start().starts_with('#') && l.contains("--online")),
        "audit.sh must not pass --online explicitly (--new implies it)"
    );
}

#[cfg(unix)]
fn fake_brew(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let brew = dir.join("brew");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n\
         case \"$1\" in\n\
           --repository) echo '{tap}' ;;\n\
           tap-new) mkdir -p '{tap}/Formula' ;;\n\
           audit) [ -f '{tap}/Formula/yonk.rb' ] || exit 3 ;;\n\
         esac\n",
        log = dir.join("log").display(),
        tap = dir.join("tap").display(),
    );
    std::fs::write(&brew, script).unwrap();
    std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).unwrap();
    brew
}

#[cfg(unix)]
#[test]
fn audit_script_audits_a_copy_of_the_formula_from_a_temp_tap() {
    let dir = std::env::temp_dir().join(format!("yonk-hbcore-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let brew = fake_brew(&dir);

    let out = Command::new("sh")
        .arg(repo_root().join("packaging/homebrew-core/audit.sh"))
        .env("BREW", &brew)
        .output()
        .expect("run audit.sh");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "audit.sh failed: {stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let log = std::fs::read_to_string(dir.join("log")).unwrap();
    // While the formula's sha256 is the placeholder, the source URL (a
    // release tarball that doesn't exist yet) is not audited.
    let placeholder = read("packaging/homebrew-core/yonk.rb")
        .contains(&format!("  sha256 \"{}\"\n", "0".repeat(64)));
    let want = if placeholder {
        "audit --new --strict --except=urls --formula yonk-audit/hbcore/yonk"
    } else {
        "audit --new --strict --formula yonk-audit/hbcore/yonk"
    };
    assert!(log.lines().any(|l| l == want), "no `{want}` call:\n{log}");
    // Newer Homebrew refuses formulae from an untrusted tap: trust it first.
    let lines: Vec<&str> = log.lines().collect();
    let trust = lines.iter().position(|l| *l == "trust yonk-audit/hbcore");
    let audit = lines.iter().position(|l| l.starts_with("audit "));
    assert!(
        matches!((trust, audit), (Some(t), Some(a)) if t < a),
        "the temp tap is not trusted before the audit:\n{log}"
    );
    let copied = std::fs::read_to_string(dir.join("tap/Formula/yonk.rb")).unwrap();
    assert_eq!(copied, read("packaging/homebrew-core/yonk.rb"));
    assert!(log
        .lines()
        .any(|l| l.starts_with("untap --force yonk-audit/hbcore")));

    // While the formula's sha256 is the placeholder, the script says so.
    assert_eq!(
        stdout.contains("all-zeros placeholder"),
        placeholder,
        "placeholder note mismatch:\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn audit_script_fails_when_brew_audit_fails() {
    let dir = std::env::temp_dir().join(format!("yonk-hbcore-auditfail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A stand-in whose `brew audit` reports a problem.
    let brew = dir.join("brew");
    std::fs::write(
        &brew,
        format!(
            "#!/bin/sh\ncase \"$1\" in --repository) echo '{d}/tap';; tap-new) mkdir -p '{d}/tap/Formula';; audit) exit 1;; esac\n",
            d = dir.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = Command::new("sh")
        .arg(repo_root().join("packaging/homebrew-core/audit.sh"))
        .env("BREW", &brew)
        .output()
        .expect("run audit.sh");
    assert!(
        !out.status.success(),
        "audit.sh passed a failing brew audit"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("brew audit failed"));
    let _ = std::fs::remove_dir_all(&dir);
}
