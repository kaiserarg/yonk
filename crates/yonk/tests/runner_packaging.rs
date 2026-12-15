//! Runs the self-hosted runner packaging tests (`packaging/runner/`) as part of
//! `cargo test`, so CI and swarm/verify.sh cover them: `yonk-runner` against a
//! stub `yonk`, `install-runner.sh` into a staging root, and static checks on
//! the Dockerfile, compose file, Kubernetes manifest and systemd unit
//! (shellcheck, PyYAML and systemd-analyze run when installed). The image build
//! itself runs in `.github/workflows/runner-image.yml`.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::process::Command;

#[test]
fn runner_packaging() {
    let script = test_support::manifest_dir().join("../../packaging/runner/tests/test-runner.sh");
    let out = Command::new("sh").arg(&script).output().expect("run sh");
    assert!(
        out.status.success(),
        "runner packaging tests failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// yonk-egi9: the Helm chart in packaging/runner/helm/yonk-runner. Static
/// checks always run; `helm lint` and the `helm template` comparison against
/// kubernetes.yaml run when helm is on PATH (CI requires it, in
/// `.github/workflows/runner-image.yml`).
#[test]
fn runner_helm_chart() {
    let script = test_support::manifest_dir().join("../../packaging/runner/tests/test-helm.sh");
    let out = Command::new("sh").arg(&script).output().expect("run sh");
    assert!(
        out.status.success(),
        "helm chart tests failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
