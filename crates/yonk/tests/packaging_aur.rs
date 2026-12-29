//! Checks on the Arch Linux AUR packages in `packaging/aur/`: `yonk` (built
//! from the crates.io tarball) and `yonk-bin` (the release binary), plus
//! `packaging/aur/update.sh`, which bumps both at release time.
//!
//! makepkg is not available on CI, so the PKGBUILDs are sourced with bash and
//! their check() and package() functions run against the yonk binary that
//! cargo built for this test. Nothing here touches the network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

const PKGS: [&str; 2] = ["yonk", "yonk-bin"];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn toml_string(line: &str, key: &str) -> Option<String> {
    let rest = line.trim().strip_prefix(key)?.trim_start();
    let v = rest.strip_prefix('=')?.trim();
    Some(v.trim_matches('"').to_string())
}

/// The version of crates/yonk/Cargo.toml, following `version.workspace = true`
/// to `[workspace.package]` in the root Cargo.toml.
fn crate_version() -> String {
    let krate = read(&repo_root().join("crates/yonk/Cargo.toml"));
    let mut in_pkg = false;
    for line in krate.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[package]";
            continue;
        }
        if in_pkg {
            if t.replace(' ', "") == "version.workspace=true" {
                break;
            }
            if let Some(v) = toml_string(t, "version") {
                return v;
            }
        }
    }
    let root = read(&repo_root().join("Cargo.toml"));
    let mut in_ws = false;
    for line in root.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_ws = t == "[workspace.package]";
            continue;
        }
        if in_ws {
            if let Some(v) = toml_string(t, "version") {
                return v;
            }
        }
    }
    panic!("no version for crates/yonk in Cargo.toml");
}

fn pkgbuild(pkg: &str) -> String {
    read(&repo_root().join("packaging/aur").join(pkg).join("PKGBUILD"))
}

/// The value of a top-level `key=value` assignment, quotes stripped.
fn assignment(src: &str, key: &str) -> Option<String> {
    src.lines().find_map(|l| {
        l.strip_prefix(key)?
            .strip_prefix('=')
            .map(|v| v.trim().trim_matches(['(', ')', '\'', '"']).to_string())
    })
}

fn srcinfo_values(pkg: &str, key: &str) -> Vec<String> {
    let src = read(&repo_root().join("packaging/aur").join(pkg).join(".SRCINFO"));
    let prefix = format!("\t{key} = ");
    src.lines()
        .filter_map(|l| l.strip_prefix(&prefix).map(str::to_string))
        .collect()
}

#[test]
fn pkgver_matches_crate_version() {
    let version = crate_version();
    for pkg in PKGS {
        let src = pkgbuild(pkg);
        assert_eq!(
            assignment(&src, "pkgver").as_deref(),
            Some(version.as_str()),
            "{pkg}/PKGBUILD pkgver must equal the crate version {version}; run packaging/aur/update.sh"
        );
        assert_eq!(
            srcinfo_values(pkg, "pkgver"),
            std::slice::from_ref(&version),
            "{pkg}/.SRCINFO pkgver must equal the crate version {version}"
        );
    }
}

#[test]
fn pkgbuilds_declare_license_url_and_functions() {
    for pkg in PKGS {
        let src = pkgbuild(pkg);
        assert_eq!(
            assignment(&src, "pkgname").as_deref(),
            Some(pkg),
            "{pkg}: pkgname"
        );
        assert_eq!(
            assignment(&src, "license").as_deref(),
            Some("Apache-2.0"),
            "{pkg}: license must be the workspace's SPDX license"
        );
        assert_eq!(
            assignment(&src, "url").as_deref(),
            Some("https://github.com/kaiserarg/yonk"),
            "{pkg}: url"
        );
        assert!(
            src.lines().any(|l| l == "package() {"),
            "{pkg}: PKGBUILD needs a package() function"
        );
        assert!(
            src.lines().any(|l| l == "check() {"),
            "{pkg}: PKGBUILD needs a check() function"
        );
        assert!(
            !src.contains("sha256sums=('SKIP')") && !src.contains("'SKIP'"),
            "{pkg}: sources must be checksummed, never SKIP"
        );
    }
}

#[test]
fn sources_follow_the_release_contract() {
    let src = pkgbuild("yonk");
    assert!(
        src.contains(
            "source=(\"$pkgname-$pkgver.tar.gz::https://static.crates.io/crates/$pkgname/$pkgname-$pkgver.crate\")"
        ),
        "yonk must build from the crates.io tarball"
    );
    assert!(src.contains("cargo build --frozen --release"));

    let bin = pkgbuild("yonk-bin");
    let release = read(&repo_root().join(".github/workflows/release.yml"));
    for (arch, target) in [
        ("x86_64", "x86_64-unknown-linux-gnu"),
        ("aarch64", "aarch64-unknown-linux-gnu"),
    ] {
        assert!(
            bin.contains(&format!(
                "source_{arch}=(\"$pkgname-$pkgver-{arch}.tar.gz::$url/releases/download/v$pkgver/$_pkgname-{target}.tar.gz\")"
            )),
            "yonk-bin: source_{arch} must be the {target} release archive"
        );
        assert!(
            release.contains(&format!("target: {target}")),
            "release.yml no longer builds {target}, which yonk-bin installs"
        );
    }
    assert!(bin.contains("conflicts=(\"$_pkgname\")"));
    assert!(bin.contains("provides=(\"$_pkgname=$pkgver\")"));
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::process::{Command, Output};

    fn ok(out: &Output, what: &str) {
        assert!(
            out.status.success(),
            "{what} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A fresh scratch directory, removed when the guard drops: also when the
    /// test panics, so a failing run never leaves copies of the 100+ MB debug
    /// binary behind in the temp dir (bead yonk-5imh).
    fn tempdir(name: &str) -> RemoveDirOnDrop {
        let dir = std::env::temp_dir().join(format!("yonk-aur-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        RemoveDirOnDrop(dir)
    }

    /// Copies the yonk binary that cargo built to `to`, for a PKGBUILD to run.
    ///
    /// Not `std::fs::copy`: that holds a writable fd on `to` in this
    /// multi-threaded test process, and a child that another test forks
    /// meanwhile inherits it until its own exec. Running `to` while any
    /// process still has it open for writing fails with ETXTBSY ("Text file
    /// busy"). `cp` writes from its own short-lived process, whose fds are
    /// closed before it exits, so no fd on `to` can leak into a sibling.
    fn copy_exe(to: &Path) {
        let out = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_yonk"))
            .arg(to)
            .output()
            .expect("run cp");
        ok(&out, &format!("cp yonk {}", to.display()));
    }

    /// How often [`run_retrying_etxtbsy`] runs a command that hit ETXTBSY
    /// before it gives up and returns the failure.
    const ETXTBSY_ATTEMPTS: u32 = 20;

    /// Whether running a process failed with ETXTBSY ("Text file busy"):
    /// either the spawn itself (errno 26 on Linux and macOS) or, for a shell
    /// that execs the binary, the shell's error message.
    fn text_file_busy(res: &std::io::Result<Output>) -> bool {
        match res {
            Err(e) => e.raw_os_error() == Some(26),
            Ok(out) => {
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr).contains("Text file busy")
            }
        }
    }

    /// Runs the command that `make` builds, and runs it again (with a short,
    /// growing back-off) while it fails with ETXTBSY. Returns the last result
    /// and how many attempts it took.
    ///
    /// [`copy_exe`] removes the race that caused ETXTBSY here: no writable fd
    /// on a copied binary ever exists in this process. This is the second
    /// line of defence: a writer outside our control (an indexer, a virus
    /// scanner, a sibling test binary) that still has the file open only
    /// delays the test instead of failing it. Every command it wraps is
    /// idempotent, so running it again is safe. Any other failure is
    /// returned at once.
    fn run_retrying_etxtbsy(mut make: impl FnMut() -> Command) -> (std::io::Result<Output>, u32) {
        let mut attempt = 1;
        loop {
            let res = make().output();
            if attempt >= ETXTBSY_ATTEMPTS || !text_file_busy(&res) {
                return (res, attempt);
            }
            std::thread::sleep(std::time::Duration::from_millis(10 * u64::from(attempt)));
            attempt += 1;
        }
    }

    /// The retry really retries: a script that is busy (held open for
    /// writing) when first run, and released shortly after, runs fine both
    /// when spawned directly and when a shell execs it.
    #[test]
    fn retry_outlasts_a_busy_binary() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir("retry");
        for (i, via_shell) in [false, true].into_iter().enumerate() {
            let exe = dir.join(format!("busy-{i}"));
            let mut f = std::fs::File::create(&exe).unwrap();
            f.write_all(b"#!/bin/sh\necho ran\n").unwrap();
            f.flush().unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            // While `f` is open for writing, running `exe` fails with ETXTBSY.
            let busy = Command::new(&exe).output();
            assert!(text_file_busy(&busy), "expected ETXTBSY, got {busy:?}");
            let release = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(150));
                drop(f);
            });
            let (res, attempts) = run_retrying_etxtbsy(|| {
                if via_shell {
                    let mut c = Command::new("bash");
                    c.arg("-c").arg(format!("'{}'", exe.display()));
                    c
                } else {
                    Command::new(&exe)
                }
            });
            release.join().unwrap();
            let out = res.unwrap_or_else(|e| panic!("run {}: {e}", exe.display()));
            ok(&out, "busy script");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "ran\n");
            assert!(attempts > 1, "via_shell={via_shell}: never retried");
        }
        // Other failures are not retried.
        let (res, attempts) = run_retrying_etxtbsy(|| Command::new("false"));
        assert!(!res.unwrap().status.success());
        assert_eq!(attempts, 1);
    }

    /// Removes its directory on drop, so a failing (panicking) test still
    /// cleans up after itself.
    struct RemoveDirOnDrop(PathBuf);

    impl std::ops::Deref for RemoveDirOnDrop {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl AsRef<Path> for RemoveDirOnDrop {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for RemoveDirOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Copying the binary and running it at once, while other threads spawn
    /// processes, never hits ETXTBSY (the race that made the package tests
    /// flaky).
    ///
    /// Each copy is the full debug binary (over 100 MB), so it is deleted as
    /// soon as it has run: at most one copy per thread exists at a time,
    /// instead of all 40 at once. The directory goes in a Drop guard, so a
    /// failure does not leave gigabytes behind in the temp dir.
    #[test]
    fn copied_binary_runs_while_other_threads_spawn() {
        let guard = tempdir("etxtbsy");
        let dir = &guard.0;
        std::thread::scope(|s| {
            for t in 0..4 {
                s.spawn(move || {
                    for i in 0..10 {
                        let exe = dir.join(format!("yonk-{t}-{i}"));
                        copy_exe(&exe);
                        // Plain output(), not run_retrying_etxtbsy: this
                        // test proves copy_exe alone avoids the race.
                        let out = Command::new(&exe)
                            .arg("--version")
                            .output()
                            .unwrap_or_else(|e| panic!("run {}: {e}", exe.display()));
                        // Delete the copy before checking the result, so
                        // it is gone even if the check panics.
                        let removed = std::fs::remove_file(&exe);
                        ok(&out, "yonk --version");
                        removed.unwrap_or_else(|e| panic!("remove {}: {e}", exe.display()));
                    }
                });
            }
        });
    }

    /// Fields of a PKGBUILD as bash sees them, one `key = value` per line,
    /// in the .SRCINFO spelling.
    fn sourced(pkg: &str) -> Vec<String> {
        let dir = repo_root().join("packaging/aur").join(pkg);
        let script = r#"set -eu
            source ./PKGBUILD
            p() { local k=$1; shift; for v in "$@"; do printf '%s = %s\n' "$k" "$v"; done; }
            p pkgname "$pkgname"; p pkgdesc "$pkgdesc"; p pkgver "$pkgver"; p pkgrel "$pkgrel"
            p url "$url"; p arch "${arch[@]}"; p license "${license[@]}"
            p makedepends "${makedepends[@]+"${makedepends[@]}"}"
            p depends "${depends[@]}"
            p provides "${provides[@]+"${provides[@]}"}"
            p conflicts "${conflicts[@]}"; p options "${options[@]}"
            p source "${source[@]+"${source[@]}"}"
            p sha256sums "${sha256sums[@]+"${sha256sums[@]}"}"
            for a in "${arch[@]}"; do
              s="source_$a[@]"; c="sha256sums_$a[@]"
              p "source_$a" "${!s+"${!s}"}"; p "sha256sums_$a" "${!c+"${!c}"}"
            done"#;
        let out = Command::new("bash")
            .current_dir(&dir)
            .args(["-c", script])
            .output()
            .expect("run bash");
        ok(&out, &format!("sourcing {pkg}/PKGBUILD"));
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn srcinfo_matches_pkgbuild() {
        for pkg in PKGS {
            let src = read(&repo_root().join("packaging/aur").join(pkg).join(".SRCINFO"));
            assert!(src.starts_with(&format!("pkgbase = {pkg}\n")));
            assert!(src.ends_with(&format!("\npkgname = {pkg}\n")));
            let mut want: Vec<String> = src
                .lines()
                .filter_map(|l| l.strip_prefix('\t').map(str::to_string))
                .collect();
            want.push(format!("pkgname = {pkg}"));
            let mut got = sourced(pkg);
            want.sort();
            got.sort();
            assert_eq!(got, want, "{pkg}/.SRCINFO is out of step with its PKGBUILD");
        }
    }

    /// Runs `set -e; source PKGBUILD; check; package` the way makepkg does,
    /// with `$srcdir` laid out like an extracted source.
    fn run_pkgbuild(pkg: &str, srcdir: &Path, pkgdir: &Path) {
        let script = format!(
            "set -e; source '{}'; cd \"$srcdir\"; check; cd \"$srcdir\"; package",
            repo_root()
                .join("packaging/aur")
                .join(pkg)
                .join("PKGBUILD")
                .display()
        );
        // check() runs the freshly copied binary: retry if it is busy.
        let (out, _) = run_retrying_etxtbsy(|| {
            let mut c = Command::new("bash");
            c.args(["-c", &script])
                .env("srcdir", srcdir)
                .env("pkgdir", pkgdir);
            c
        });
        ok(
            &out.expect("run bash"),
            &format!("{pkg} check() and package()"),
        );
        let installed = pkgdir.join("usr/bin/yonk");
        let meta = std::fs::metadata(&installed)
            .unwrap_or_else(|e| panic!("{pkg}: {} not installed: {e}", installed.display()));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(meta.permissions().mode() & 0o777, 0o755, "{pkg}: mode");
    }

    #[test]
    fn source_package_check_and_package_run() {
        let dir = tempdir("src");
        let srcdir = dir.join("src");
        let release = srcdir.join(format!("yonk-{}/target/release", crate_version()));
        std::fs::create_dir_all(&release).unwrap();
        copy_exe(&release.join("yonk"));
        run_pkgbuild("yonk", &srcdir, &dir.join("pkg"));
        // check() really merged: both sides' edits are in its output.
        let merged = read(&srcdir.join("smoke/out.py"));
        assert!(merged.contains("return 10") && merged.contains("return 20"));
    }

    #[test]
    fn bin_package_check_and_package_run() {
        let dir = tempdir("bin");
        let srcdir = dir.join("src");
        std::fs::create_dir_all(&srcdir).unwrap();
        copy_exe(&srcdir.join("yonk"));
        run_pkgbuild("yonk-bin", &srcdir, &dir.join("pkg"));
    }

    /// A scratch copy of packaging/aur and Cargo.toml, so update.sh can
    /// rewrite it.
    fn scratch(name: &str) -> RemoveDirOnDrop {
        let dir = tempdir(name);
        let root = repo_root();
        std::fs::copy(root.join("Cargo.toml"), dir.join("Cargo.toml")).unwrap();
        for pkg in PKGS {
            let to = dir.join("packaging/aur").join(pkg);
            std::fs::create_dir_all(&to).unwrap();
            for f in ["PKGBUILD", ".SRCINFO"] {
                std::fs::copy(root.join("packaging/aur").join(pkg).join(f), to.join(f)).unwrap();
            }
        }
        std::fs::copy(
            root.join("packaging/aur/update.sh"),
            dir.join("packaging/aur/update.sh"),
        )
        .unwrap();
        dir
    }

    const SHA_X86: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const SHA_ARM: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn update(dir: &Path, args: &[&str]) -> Output {
        Command::new("sh")
            .arg(dir.join("packaging/aur/update.sh"))
            .args(args)
            .current_dir(dir)
            .output()
            .expect("run sh")
    }

    fn files(dir: &Path) -> Vec<String> {
        PKGS.iter()
            .flat_map(|p| {
                ["PKGBUILD", ".SRCINFO"].map(|f| read(&dir.join("packaging/aur").join(p).join(f)))
            })
            .collect()
    }

    #[test]
    fn update_script_bumps_versions_and_checksums() {
        let dir = scratch("update");
        std::fs::write(
            dir.join("SHA256SUMS"),
            format!(
                "{SHA_X86}  yonk-x86_64-unknown-linux-gnu.tar.gz\n{SHA_ARM}  yonk-aarch64-unknown-linux-gnu.tar.gz\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("yonk.crate"), "not really a crate\n").unwrap();
        let crate_sha = {
            let out = Command::new("sh")
                .args([
                    "-c",
                    "sha256sum yonk.crate 2>/dev/null || shasum -a 256 yonk.crate",
                ])
                .current_dir(&dir)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()[..64].to_string()
        };

        ok(
            &update(&dir, &["v9.8.7", "SHA256SUMS", "yonk.crate"]),
            "update.sh v9.8.7",
        );
        let [src, src_info, bin, bin_info] = <[String; 4]>::try_from(files(&dir)).unwrap();
        assert!(src.contains("\npkgver=9.8.7\npkgrel=1\n"));
        assert!(src.contains(&format!("sha256sums=('{crate_sha}')")));
        assert!(bin.contains("\npkgver=9.8.7\npkgrel=1\n"));
        assert!(bin.contains(&format!("sha256sums_x86_64=('{SHA_X86}')")));
        assert!(bin.contains(&format!("sha256sums_aarch64=('{SHA_ARM}')")));
        assert!(src_info.contains(
            "\tsource = yonk-9.8.7.tar.gz::https://static.crates.io/crates/yonk/yonk-9.8.7.crate\n"
        ));
        assert!(src_info.contains(&format!("\tsha256sums = {crate_sha}\n")));
        assert!(bin_info.contains("\tprovides = yonk=9.8.7\n"));
        assert!(bin_info.contains(
            "\tsource_aarch64 = yonk-bin-9.8.7-aarch64.tar.gz::https://github.com/kaiserarg/yonk/releases/download/v9.8.7/yonk-aarch64-unknown-linux-gnu.tar.gz\n"
        ));
        assert!(bin_info.contains(&format!("\tsha256sums_x86_64 = {SHA_X86}\n")));

        // Same version again: pkgrel is kept (a packaging-only rebuild bumps
        // it by hand), and no argument means the Cargo.toml version.
        for f in ["yonk/PKGBUILD", "yonk/.SRCINFO"] {
            let p = dir.join("packaging/aur").join(f);
            let s = read(&p)
                .replace("pkgrel=1", "pkgrel=3")
                .replace("pkgrel = 1", "pkgrel = 3");
            std::fs::write(&p, s).unwrap();
        }
        ok(
            &update(&dir, &["9.8.7", "SHA256SUMS", "yonk.crate"]),
            "update.sh same version",
        );
        assert!(files(&dir)[0].contains("\npkgrel=3\n"));
        ok(
            &update(&dir, &["", "SHA256SUMS", "yonk.crate"]),
            "update.sh default version",
        );
        let version = crate_version();
        assert!(files(&dir)[2].contains(&format!("\npkgver={version}\npkgrel=1\n")));
    }

    #[test]
    fn update_script_refuses_bad_checksums_and_changes_nothing() {
        let dir = scratch("refuse");
        std::fs::write(dir.join("yonk.crate"), "x").unwrap();
        let before = files(&dir);
        for (name, sums) in [
            ("missing aarch64", format!("{SHA_X86}  yonk-x86_64-unknown-linux-gnu.tar.gz\n")),
            (
                "malformed",
                format!("{SHA_X86}  yonk-x86_64-unknown-linux-gnu.tar.gz\nnothex  yonk-aarch64-unknown-linux-gnu.tar.gz\n"),
            ),
        ] {
            std::fs::write(dir.join("SHA256SUMS"), sums).unwrap();
            let out = update(&dir, &["1.2.3", "SHA256SUMS", "yonk.crate"]);
            assert!(!out.status.success(), "{name}: update.sh must fail");
            assert_eq!(files(&dir), before, "{name}: update.sh changed files");
        }
        let out = update(&dir, &["1.2.3; rm -rf /", "SHA256SUMS", "yonk.crate"]);
        assert!(!out.status.success(), "invalid version must be refused");
        assert_eq!(files(&dir), before);
    }

    /// shellcheck is preinstalled on GitHub's ubuntu runners; locally it runs
    /// only when installed.
    #[test]
    fn shellcheck_aur_scripts() {
        let root = repo_root();
        let Ok(out) = Command::new("shellcheck")
            .args(["-s", "sh"])
            .arg(root.join("packaging/aur/update.sh"))
            .output()
        else {
            eprintln!("shellcheck not found on PATH; skipping (CI runs it)");
            return;
        };
        ok(&out, "shellcheck update.sh");
        let out = Command::new("shellcheck")
            .args(["-s", "bash", "-e", "SC2034,SC2154,SC2164"])
            .arg(root.join("packaging/aur/yonk/PKGBUILD"))
            .arg(root.join("packaging/aur/yonk-bin/PKGBUILD"))
            .output()
            .unwrap();
        ok(&out, "shellcheck PKGBUILDs");
    }
}
