//! Windows packaging: `install.ps1`, the Scoop manifest and the winget
//! manifests (owned by `packaging/scoop/`, `packaging/winget/`). The manifests
//! are checked against the release asset table in `packaging/README.md` and
//! the release workflow; `install_ps1_smoke` runs the installer against a
//! local release zip when PowerShell is on PATH (`YONK_REQUIRE_PWSH=1` makes a
//! missing PowerShell a failure; `.github/workflows/windows.yml` sets it on
//! `windows-latest`, guarded by `windows_workflow_runs_install_ps1_smoke`).

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const ZIP: &str = "yonk-x86_64-pc-windows-msvc.zip";
const SHA_PLACEHOLDER: &str = "@SHA256_X86_64_PC_WINDOWS_MSVC@";
/// Windows ARM64 (bead yonk-5s5v): in the Scoop manifest, not in winget.
const ARM64_ZIP: &str = "yonk-aarch64-pc-windows-msvc.zip";
const ARM64_SHA_PLACEHOLDER: &str = "@SHA256_AARCH64_PC_WINDOWS_MSVC@";
const WINGET_FILES: [&str; 3] = [
    "kaiserarg.yonk.yaml",
    "kaiserarg.yonk.installer.yaml",
    "kaiserarg.yonk.locale.en-US.yaml",
];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Every `yonk-<target>.zip` literal in `text`.
fn zip_names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = text;
    while let Some(i) = rest.find("yonk-") {
        let tail = &rest[i..];
        let len = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
            .unwrap_or(tail.len());
        let word = &tail[..len];
        if let Some(target) = word
            .strip_prefix("yonk-")
            .and_then(|w| w.strip_suffix(".zip"))
        {
            if target.contains('-') && !target.contains('$') {
                out.insert(word.to_string());
            }
        }
        rest = &tail[5..];
    }
    out
}

/// The flat `key: value` pairs of a winget manifest (list items included,
/// in order). Enough for the fixed shape of our templates; no YAML crate.
fn yaml_pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let l = l.strip_prefix("- ").unwrap_or(l);
            let (k, v) = l.split_once(':')?;
            let v = v.trim().trim_matches('"').to_string();
            Some((k.trim().to_string(), v))
        })
        .collect()
}

fn yaml_get<'a>(pairs: &'a [(String, String)], key: &str) -> Vec<&'a str> {
    pairs
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .collect()
}

fn release_url(version: &str) -> String {
    asset_url(version, ZIP)
}

fn asset_url(version: &str, zip: &str) -> String {
    format!("https://github.com/kaiserarg/yonk/releases/download/v{version}/{zip}")
}

/// Checks a Scoop manifest (template or rendered) for `version` and the x64
/// and ARM64 zips' hashes.
fn check_scoop(text: &str, version: &str, hash: &str, arm64_hash: &str) {
    let m: serde_json::Value = serde_json::from_str(text).expect("scoop manifest is JSON");
    assert_eq!(m["version"], version);
    let x64 = &m["architecture"]["64bit"];
    assert_eq!(x64["url"], release_url(version).as_str(), "scoop url");
    assert_eq!(x64["hash"], hash, "scoop hash");
    let arm64 = &m["architecture"]["arm64"];
    assert_eq!(
        arm64["url"],
        asset_url(version, ARM64_ZIP).as_str(),
        "scoop arm64 url"
    );
    assert_eq!(arm64["hash"], arm64_hash, "scoop arm64 hash");
    let auto_arm64 = &m["autoupdate"]["architecture"]["arm64"];
    assert_eq!(
        auto_arm64["url"],
        asset_url("$version", ARM64_ZIP).as_str(),
        "autoupdate arm64 url"
    );
    assert_eq!(
        auto_arm64["hash"], m["autoupdate"]["architecture"]["64bit"]["hash"],
        "both architectures read SHA256SUMS the same way"
    );
    assert_eq!(m["bin"], "yonk.exe", "the zip holds yonk.exe at its root");
    let auto = &m["autoupdate"]["architecture"]["64bit"];
    assert_eq!(
        auto["url"],
        release_url("$version").as_str(),
        "autoupdate url"
    );
    assert_eq!(
        auto["hash"]["url"],
        "https://github.com/kaiserarg/yonk/releases/download/v$version/SHA256SUMS"
    );
    assert!(auto["hash"]["regex"]
        .as_str()
        .is_some_and(|r| r.contains("$basename")));
    assert_eq!(m["checkver"]["github"], "https://github.com/kaiserarg/yonk");
}

/// Checks the three winget manifests in `dir` for `version` and `hash`.
fn check_winget(dir: &Path, version: &str, hash: &str) {
    for f in WINGET_FILES {
        let text = std::fs::read_to_string(dir.join(f)).unwrap_or_else(|e| panic!("read {f}: {e}"));
        let p = yaml_pairs(&text);
        assert_eq!(yaml_get(&p, "PackageIdentifier"), ["kaiserarg.yonk"], "{f}");
        assert_eq!(yaml_get(&p, "PackageVersion"), [version], "{f}");
        assert_eq!(yaml_get(&p, "ManifestVersion"), ["1.6.0"], "{f}");
    }
    let inst = yaml_pairs(&std::fs::read_to_string(dir.join(WINGET_FILES[1])).unwrap());
    assert_eq!(
        yaml_get(&inst, "InstallerUrl"),
        [release_url(version).as_str()]
    );
    assert_eq!(yaml_get(&inst, "InstallerSha256"), [hash]);
    assert_eq!(yaml_get(&inst, "Architecture"), ["x64"]);
    assert_eq!(yaml_get(&inst, "InstallerType"), ["zip"]);
    assert_eq!(yaml_get(&inst, "NestedInstallerType"), ["portable"]);
    assert_eq!(yaml_get(&inst, "RelativeFilePath"), ["yonk.exe"]);
    assert_eq!(yaml_get(&inst, "PortableCommandAlias"), ["yonk"]);
    let ver = yaml_pairs(&std::fs::read_to_string(dir.join(WINGET_FILES[0])).unwrap());
    assert_eq!(yaml_get(&ver, "ManifestType"), ["version"]);
    assert_eq!(yaml_get(&ver, "DefaultLocale"), ["en-US"]);
}

#[test]
fn windows_manifests_match_release_assets() {
    // The asset table, the release workflow and install.ps1 agree on one zip.
    let readme = read("packaging/README.md");
    let documented = zip_names(&readme);
    assert_eq!(
        documented,
        BTreeSet::from([ZIP.to_string(), ARM64_ZIP.to_string()]),
        "packaging/README.md asset table must list exactly the Windows zips"
    );
    let release = read(".github/workflows/release.yml");
    assert!(release.contains("- target: x86_64-pc-windows-msvc"));
    assert!(release.contains("- target: aarch64-pc-windows-msvc"));
    assert!(
        release.contains(&format!("  {ARM64_ZIP}")),
        "release.yml checks the ARM64 zip is in SHA256SUMS"
    );
    assert!(release.contains(r#"asset="yonk-${TARGET}.zip""#));
    assert!(release.contains("7z a -tzip \"../dist/${asset}\" yonk.exe"));
    assert!(
        release.contains(&format!("  {ZIP}")),
        "release.yml checks the zip is in SHA256SUMS"
    );
    let ps1 = read("install.ps1");
    assert!(ps1.contains("$asset = \"yonk-$target.zip\""));
    assert!(ps1.contains("'x86_64-pc-windows-msvc'"));
    assert!(ps1.contains("\"$base/SHA256SUMS\""));
    assert!(ps1.contains("releases/latest/download"));

    // The committed templates.
    check_scoop(
        &read("packaging/scoop/yonk.json"),
        "@VERSION@",
        SHA_PLACEHOLDER,
        ARM64_SHA_PLACEHOLDER,
    );
    check_winget(
        &repo_root().join("packaging/winget"),
        "@VERSION@",
        SHA_PLACEHOLDER,
    );
    for f in WINGET_FILES {
        let zips = zip_names(&read(&format!("packaging/winget/{f}")));
        assert!(zips.is_subset(&documented), "{f} names {zips:?}");
    }
}

#[cfg(unix)]
fn tmpdir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("packaging-windows-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(unix)]
#[test]
fn render_scripts_fill_windows_manifests() {
    let root = repo_root();
    let dir = tmpdir("render");
    let sha = "0123456789abcdef".repeat(4);
    let other = "f".repeat(64);
    let arm64_sha = "fedcba9876543210".repeat(4);
    let sums = dir.join("SHA256SUMS");
    std::fs::write(
        &sums,
        format!(
            "{other}  yonk-x86_64-unknown-linux-gnu.tar.gz\n{sha}  {ZIP}\n{arm64_sha}  {ARM64_ZIP}\n"
        ),
    )
    .unwrap();

    let out = Command::new("sh")
        .arg(root.join("packaging/scoop/render-manifest.sh"))
        .args(["v1.2.3"])
        .arg(&sums)
        .output()
        .expect("run sh");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    check_scoop(
        &String::from_utf8(out.stdout).unwrap(),
        "1.2.3",
        &sha,
        &arm64_sha,
    );

    let wdir = dir.join("winget");
    let out = Command::new("sh")
        .arg(root.join("packaging/winget/render-manifests.sh"))
        .args(["1.2.3"])
        .arg(&sums)
        .arg(&wdir)
        .output()
        .expect("run sh");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    check_winget(&wdir, "1.2.3", &sha.to_ascii_uppercase());
    for f in WINGET_FILES {
        let text = std::fs::read_to_string(wdir.join(f)).unwrap();
        assert!(!text.contains('@'), "{f} left a placeholder:\n{text}");
        assert!(!text.contains("# Template:"), "{f} kept the template note");
    }

    // Missing or malformed checksum: refuse, write nothing.
    for (case, body) in [
        (
            "missing",
            format!("{other}  yonk-x86_64-apple-darwin.tar.gz\n"),
        ),
        ("malformed", format!("{}  {ZIP}\n", "z".repeat(64))),
        ("short", format!("abc123  {ZIP}\n")),
    ] {
        let bad = dir.join(format!("SUMS-{case}"));
        std::fs::write(&bad, body).unwrap();
        let out = Command::new("sh")
            .arg(root.join("packaging/scoop/render-manifest.sh"))
            .arg("1.2.3")
            .arg(&bad)
            .output()
            .unwrap();
        assert!(!out.status.success(), "scoop render accepted {case}");
        assert!(
            out.stdout.is_empty(),
            "scoop render wrote output for {case}"
        );
        let wbad = dir.join(format!("winget-{case}"));
        let out = Command::new("sh")
            .arg(root.join("packaging/winget/render-manifests.sh"))
            .arg("1.2.3")
            .arg(&bad)
            .arg(&wbad)
            .output()
            .unwrap();
        assert!(!out.status.success(), "winget render accepted {case}");
        assert!(!wbad.exists(), "winget render wrote files for {case}");
    }
    // Scoop needs the ARM64 zip too: refuse without it, or with a malformed one.
    for (case, body) in [
        ("arm64-missing", format!("{sha}  {ZIP}\n")),
        (
            "arm64-malformed",
            format!("{sha}  {ZIP}\n{}  {ARM64_ZIP}\n", "z".repeat(64)),
        ),
    ] {
        let bad = dir.join(format!("SUMS-{case}"));
        std::fs::write(&bad, body).unwrap();
        let out = Command::new("sh")
            .arg(root.join("packaging/scoop/render-manifest.sh"))
            .arg("1.2.3")
            .arg(&bad)
            .output()
            .unwrap();
        assert!(!out.status.success(), "scoop render accepted {case}");
        assert!(
            out.stdout.is_empty(),
            "scoop render wrote output for {case}"
        );
    }
    // Invalid version.
    let out = Command::new("sh")
        .arg(root.join("packaging/scoop/render-manifest.sh"))
        .arg("1.2/3")
        .arg(&sums)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

/// shellcheck is preinstalled on GitHub's ubuntu runners; locally it runs
/// only when installed.
#[cfg(unix)]
#[test]
fn shellcheck_windows_render_scripts() {
    let root = repo_root();
    let Ok(out) = Command::new("shellcheck")
        .args(["-s", "sh"])
        .arg(root.join("packaging/scoop/render-manifest.sh"))
        .arg(root.join("packaging/winget/render-manifests.sh"))
        .output()
    else {
        eprintln!("shellcheck not found on PATH; skipping (CI runs it)");
        return;
    };
    assert!(
        out.status.success(),
        "shellcheck failed:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Copies the yonk binary that cargo built to `to`, to run it from there.
///
/// Not `std::fs::copy` on Unix: that holds a writable fd on `to` in this
/// multi-threaded test process, and a child that another test forks
/// meanwhile inherits it until its own exec, so running `to` can fail with
/// ETXTBSY ("Text file busy"). `cp` writes from its own short-lived process.
/// Same fix as `copy_exe` in packaging_aur.rs.
fn copy_exe(to: &Path) {
    if cfg!(unix) {
        let out = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_yonk"))
            .arg(to)
            .output()
            .expect("run cp");
        assert!(
            out.status.success(),
            "cp yonk {}: {}",
            to.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    } else {
        std::fs::copy(env!("CARGO_BIN_EXE_yonk"), to).expect("copy yonk");
    }
}

fn find_powershell() -> Option<&'static str> {
    ["pwsh", "powershell"].into_iter().find(|exe| {
        Command::new(exe)
            .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

fn ps(exe: &str, script: &str, envs: &[(&str, &Path)]) -> std::process::Output {
    let mut cmd = Command::new(exe);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        script,
    ]);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("run PowerShell")
}

/// Runs install.ps1 against a local release (a zip holding this build's yonk
/// binary as yonk.exe, plus SHA256SUMS), then the installed `yonk --version`.
/// Also checks that a checksum mismatch installs nothing.
#[test]
fn install_ps1_smoke() {
    let Some(exe) = find_powershell() else {
        assert!(
            std::env::var("YONK_REQUIRE_PWSH").as_deref() != Ok("1"),
            "YONK_REQUIRE_PWSH=1 but neither pwsh nor powershell is on PATH"
        );
        eprintln!("PowerShell not found; skipping install_ps1_smoke (windows.yml runs it)");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("install-ps1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let stage = dir.join("stage");
    let release = dir.join("release");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::create_dir_all(&release).unwrap();
    copy_exe(&stage.join("yonk.exe"));

    // Build the release the way release.yml does: zip with yonk.exe at the
    // root, and a sha256sum-style SHA256SUMS line.
    let out = ps(
        exe,
        &format!(
            "$ErrorActionPreference='Stop'; \
             Compress-Archive -Path (Join-Path $env:STAGE 'yonk.exe') -DestinationPath (Join-Path $env:REL '{ZIP}'); \
             $h = (Get-FileHash -Algorithm SHA256 (Join-Path $env:REL '{ZIP}')).Hash.ToLowerInvariant(); \
             [IO.File]::WriteAllText((Join-Path $env:REL 'SHA256SUMS'), \"$h  {ZIP}`n\")"
        ),
        &[("STAGE", &stage), ("REL", &release)],
    );
    assert!(
        out.status.success(),
        "build zip: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let install = |bin: &Path| {
        ps(
            exe,
            "& (Join-Path $env:YONK_REPO 'install.ps1')",
            &[
                ("YONK_REPO", &repo_root()),
                ("YONK_DOWNLOAD_URL", &release),
                ("YONK_INSTALL_DIR", bin),
                ("YONK_NO_MODIFY_PATH", Path::new("1")),
            ],
        )
    };

    let bin = dir.join("bin");
    let out = install(&bin);
    assert!(
        out.status.success(),
        "install.ps1 failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let installed = bin.join("yonk.exe");
    assert!(installed.is_file(), "no {}", installed.display());
    #[cfg(unix)]
    {
        // Zips carry no Unix mode bits; only needed when testing on pwsh/Linux.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let v = Command::new(&installed)
        .arg("--version")
        .output()
        .expect("run yonk");
    assert!(v.status.success());
    let v = String::from_utf8_lossy(&v.stdout);
    assert!(
        v.contains(env!("CARGO_PKG_VERSION")),
        "yonk --version printed {v}"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&bin)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != "yonk.exe")
        .collect();
    assert!(leftovers.is_empty(), "staging files left: {leftovers:?}");

    // Checksum mismatch: refuse and install nothing.
    std::fs::write(
        release.join("SHA256SUMS"),
        format!("{}  {ZIP}\n", "0".repeat(64)),
    )
    .unwrap();
    let bad_bin = dir.join("bin-mismatch");
    let out = install(&bad_bin);
    assert!(!out.status.success(), "install.ps1 accepted a bad checksum");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("checksum mismatch")
            || String::from_utf8_lossy(&out.stdout).contains("checksum mismatch")
    );
    assert!(!bad_bin.join("yonk.exe").exists());

    // Missing entry: refuse.
    std::fs::write(
        release.join("SHA256SUMS"),
        format!("{}  other.zip\n", "0".repeat(64)),
    )
    .unwrap();
    let out = install(&bad_bin);
    assert!(
        !out.status.success(),
        "install.ps1 accepted a missing checksum"
    );
    assert!(!bad_bin.join("yonk.exe").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

/// Each `paths:` list of the workflow's triggers, in order.
fn trigger_paths(wf: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut lines = wf.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim() != "paths:" {
            continue;
        }
        let mut list = Vec::new();
        while let Some(item) = lines.peek().and_then(|l| l.trim().strip_prefix("- ")) {
            list.push(item.trim_matches('"').to_string());
            lines.next();
        }
        out.push(list);
    }
    out
}

/// yonk-i7xt: the Windows workflow runs install_ps1_smoke on windows-latest
/// with PowerShell required, and triggers on the installer, the manifests and
/// this test file, for both pull requests and pushes (main only, after landing).
#[test]
fn windows_workflow_runs_install_ps1_smoke() {
    let wf = read(".github/workflows/windows.yml");
    let lists = trigger_paths(&wf);
    assert_eq!(lists.len(), 2, "pull_request and push each filter paths");
    for list in &lists {
        for p in [
            "install.ps1",
            "packaging/scoop/**",
            "packaging/winget/**",
            "crates/yonk/tests/packaging_windows.rs",
            ".github/workflows/windows.yml",
        ] {
            assert!(list.iter().any(|x| x == p), "windows.yml paths lack {p}");
        }
    }
    assert!(wf.contains("branches: [main]"));
    assert!(wf.contains("runs-on: windows-latest"));

    let start = wf
        .find("- name: cargo test (install.ps1 smoke)")
        .expect("windows.yml has the install.ps1 smoke step");
    let step = &wf[start..];
    let step = step[1..]
        .find("\n      - ")
        .map_or(step, |end| &step[..end + 1]);
    for needle in [
        "if: ${{ !cancelled() }}",
        "shell: pwsh",
        "YONK_REQUIRE_PWSH: \"1\"",
        "cargo test -p yonk --locked --test packaging_windows -- --exact install_ps1_smoke",
        "if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }",
        "'test result: ok\\. 1 passed'",
    ] {
        assert!(
            step.contains(needle),
            "smoke step lacks `{needle}`:\n{step}"
        );
    }
}
