//! yonk-8wya: `.github/workflows/pypi.yml` builds the yonk-core Python
//! wheels (crates/yonk-py) with maturin on release tags and publishes them to
//! PyPI with trusted publishing. Guards the trigger, that only stable tags
//! publish, least privilege (OIDC in the publish job only, no stored token),
//! the wheel matrix and smoke test, the pinned actions, and that the package
//! it publishes is the one crates/yonk-py/pyproject.toml names.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

const WF: &str = ".github/workflows/pypi.yml";

/// Whether `line` is at job-key depth (exactly two spaces of indent).
fn job_depth(line: &str) -> bool {
    line.starts_with("  ") && !line.starts_with("   ")
}

/// The block of job `name`: its key line up to the next line at job depth.
fn job_block<'a>(wf: &'a str, name: &str) -> &'a str {
    let key = format!("\n  {name}:\n");
    let start = wf.find(&key).unwrap_or_else(|| panic!("no job {name}")) + 1;
    let rest = &wf[start..];
    let body = rest.find('\n').map_or(rest.len(), |i| i + 1);
    let mut off = body;
    for line in rest[body..].split_inclusive('\n') {
        if job_depth(line) {
            break;
        }
        off += line.len();
    }
    &rest[..off]
}

/// The part of the workflow before `jobs:`.
fn header(wf: &str) -> &str {
    &wf[..wf.find("\njobs:\n").expect("jobs:")]
}

/// The job names, in order.
fn jobs(wf: &str) -> Vec<&str> {
    let body = &wf[wf.find("\njobs:\n").expect("jobs:") + 7..];
    body.lines()
        .filter(|l| job_depth(l) && l.trim_end().ends_with(':') && !l.trim().starts_with('#'))
        .map(|l| l.trim().trim_end_matches(':'))
        .collect()
}

#[test]
fn pypi_workflow_runs_on_release_tags_only() {
    let wf = read(WF);
    let head = header(&wf);
    assert!(
        head.contains("on:\n  push:\n    tags: [\"v*\"]\n"),
        "pypi.yml must run on the v* release tags:\n{head}"
    );
    for not in ["pull_request", "branches:", "workflow_dispatch", "schedule"] {
        assert!(!head.contains(not), "pypi.yml must not run on `{not}`");
    }
    assert!(head
        .contains("concurrency:\n  group: pypi-${{ github.ref }}\n  cancel-in-progress: false\n"));
    assert_eq!(jobs(&wf), ["check-version", "wheels", "sdist", "publish"]);
}

#[test]
fn only_stable_tags_publish() {
    let wf = read(WF);
    let check = job_block(&wf, "check-version");
    for needle in [
        "if [ \"$TAG\" != \"v$version\" ]; then",
        "*-*) prerelease=true ;;",
        "*) prerelease=false ;;",
        "echo \"prerelease=$prerelease\" >> \"$GITHUB_OUTPUT\"",
        "prerelease: ${{ steps.version.outputs.prerelease }}",
    ] {
        assert!(check.contains(needle), "check-version lacks `{needle}`");
    }
    let publish = job_block(&wf, "publish");
    assert!(publish.contains("    needs: [check-version, wheels, sdist]\n"));
    assert!(
        publish.contains(
            "    if: needs.check-version.outputs.prerelease == 'false' && vars.PYPI_TRUSTED_PUBLISHER == 'true'\n"
        ),
        "publish must skip pre-release tags, and every tag until PyPI is set up:\n{publish}"
    );
    // Nothing but the publish job uploads anywhere.
    assert_eq!(wf.matches("pypa/gh-action-pypi-publish@").count(), 1);
    assert!(!wf.contains("test.pypi.org") && !wf.contains("repository-url"));
}

#[test]
fn trusted_publishing_with_least_privilege() {
    let wf = read(WF);
    assert!(
        header(&wf).contains("\npermissions:\n  contents: read\n"),
        "the workflow default must be read-only"
    );
    let publish = job_block(&wf, "publish");
    assert!(
        publish.contains("    permissions:\n")
            && publish.contains("      id-token: write\n")
            && !publish.contains("contents: write"),
        "publish gets id-token: write and nothing else:\n{publish}"
    );
    assert!(publish.contains("    environment:\n      name: pypi\n"));
    // OIDC only, so exactly one id-token grant and no stored PyPI secret.
    let code: String = wf
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(code.matches("id-token: write").count(), 1);
    assert_eq!(code.matches(": write").count(), 1, "no other write access");
    for secret in ["secrets.", "password:", "PYPI_TOKEN", "TWINE_"] {
        assert!(!wf.contains(secret), "pypi.yml must not use `{secret}`");
    }
    for job in ["check-version", "wheels", "sdist"] {
        assert!(
            !job_block(&wf, job).contains("permissions:"),
            "{job} must keep the read-only default"
        );
    }
    // The maintainer's one-time setup is written down where they will look.
    for needle in [
        "trusted publisher",
        "`yonk-core`",
        "workflow `pypi.yml`",
        "environment `pypi`",
        "PYPI_TRUSTED_PUBLISHER",
    ] {
        assert!(header(&wf).contains(needle), "setup notes lack `{needle}`");
    }
}

#[test]
fn wheels_cover_the_release_platforms_and_are_smoke_tested() {
    let wf = read(WF);
    let wheels = job_block(&wf, "wheels");
    for key in [
        "linux-x86_64",
        "linux-aarch64",
        "macos-x86_64",
        "macos-aarch64",
        "windows-x64",
    ] {
        assert!(
            wheels.contains(&format!("- key: {key}\n")),
            "no {key} wheel"
        );
    }
    assert_eq!(wheels.matches("manylinux: auto").count(), 2);
    assert!(wheels.contains("args: --release --locked --out dist -m crates/yonk-py/Cargo.toml"));
    // At least one native leg per OS runs the smoke test on the built wheel,
    // installed offline from dist/ into a clean venv.
    assert_eq!(wheels.matches("smoke: true").count(), 3);
    for needle in [
        "if: matrix.smoke",
        "pip install --no-index --find-links dist yonk-core",
        "crates/yonk-py/tests/smoke_wheel.py",
    ] {
        assert!(wheels.contains(needle), "wheels job lacks `{needle}`");
    }
    assert!(job_block(&wf, "sdist").contains("command: sdist"));
    let publish = job_block(&wf, "publish");
    assert!(publish.contains("pattern: pypi-*") && publish.contains("merge-multiple: true"));
    assert!(publish.contains("packages-dir: dist/"));

    let smoke = read("crates/yonk-py/tests/smoke_wheel.py");
    assert!(smoke.contains("import yonk") && smoke.contains("yonk.merge("));
}

#[test]
fn every_action_is_pinned_by_commit() {
    let wf = read(WF);
    let uses: Vec<&str> = wf
        .lines()
        .filter_map(|l| l.trim().trim_start_matches("- ").strip_prefix("uses: "))
        .collect();
    assert!(uses.len() >= 8, "{uses:?}");
    for u in uses {
        let (_, rev) = u.split_once('@').unwrap_or_else(|| panic!("unpinned: {u}"));
        assert!(
            rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit()),
            "{u} must be pinned by a full commit hash"
        );
    }
}

#[test]
fn publishes_the_package_pyproject_names() {
    let pyproject = read("crates/yonk-py/pyproject.toml");
    assert!(pyproject.contains("\nname = \"yonk-core\"\n"));
    assert!(pyproject.contains("build-backend = \"maturin\""));
    let wf = read(WF);
    assert!(wf.contains("url: https://pypi.org/project/yonk-core/"));
    let readme = read("crates/yonk-py/README.md");
    assert!(readme.contains(".github/workflows/pypi.yml"));
    assert!(readme.contains("`PYPI_TRUSTED_PUBLISHER`"));
}
