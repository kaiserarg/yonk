//! The `version` the public GitHub Actions install by default is a release
//! that exists: the one README.md's Install section names. setup-yonk.sh and
//! install.sh run against a fake release server that has only a beta, which
//! GitHub's "latest" skips. No network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

const ACTIONS: [&str; 4] = [
    "setup-action/action.yml",
    "action/action.yml",
    "action/queue/action.yml",
    "verify-action/action.yml",
];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn readme_version() -> String {
    let readme = read("README.md");
    let rest = readme
        .split_once("these install `")
        .expect("README.md's Install section says which version it installs")
        .1;
    rest.split_once('`').unwrap().0.to_string()
}

/// The `default:` of the input `version`, without quotes.
fn default_version(action: &str) -> String {
    let yml = read(action);
    let input = yml
        .split_once("\n  version:\n")
        .unwrap_or_else(|| panic!("{action} has no input `version`"))
        .1;
    input
        .lines()
        .take_while(|l| l.starts_with("    "))
        .find_map(|l| l.trim().strip_prefix("default: "))
        .unwrap_or_else(|| panic!("`version` of {action} has no default"))
        .trim_matches('"')
        .to_string()
}

#[test]
fn the_actions_install_the_version_the_readme_names() {
    let want = readme_version();
    for action in ACTIONS {
        assert_eq!(default_version(action), want, "{action}");
    }
}

#[test]
fn the_action_readmes_name_only_that_version() {
    let want = readme_version();
    for readme in [
        "setup-action/README.md",
        "action/README.md",
        "verify-action/README.md",
    ] {
        let text = read(readme);
        let row = format!("| `version` | `{want}` |");
        assert!(text.contains(&row), "{readme} lacks {row}");
        for line in text.lines() {
            if let Some(shown) = line.trim().strip_prefix("version: ") {
                assert_eq!(shown, want, "{readme}: {line}");
            }
        }
    }
}

#[cfg(unix)]
mod script {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Command, Output};

    const TARGET: &str = "x86_64-unknown-linux-gnu";

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn executable(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A directory whose `bin/curl` stands for GitHub with one release, the
    /// beta: `releases/latest` has no tag to redirect to and no assets.
    fn server(tag: &str) -> Tmp {
        let root =
            std::env::temp_dir().join(format!("yonk-action-version-{tag}-{}", std::process::id()));
        let beta = root.join(format!("v{}", readme_version()));
        for dir in [&root.join("bin"), &root.join("stage"), &beta] {
            std::fs::create_dir_all(dir).unwrap();
        }
        executable(
            &root.join("stage/yonk"),
            &format!("#!/bin/sh\necho 'yonk {}'\n", readme_version()),
        );
        let asset = format!("yonk-{TARGET}.tar.gz");
        let packed = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "tar -C ../stage -czf {asset} yonk && \
                 (sha256sum {asset} 2>/dev/null || shasum -a 256 {asset}) > SHA256SUMS"
            ))
            .current_dir(&beta)
            .status()
            .unwrap();
        assert!(packed.success());
        executable(
            &root.join("bin/curl"),
            r#"#!/bin/sh
out= url= effective=
while [ $# -gt 0 ]; do
    case "$1" in
        -o) out=$2; shift ;;
        -w) effective=1; shift ;;
        *://*) url=$1 ;;
    esac
    shift
done
if [ -n "$effective" ]; then
    printf '%s' "${url%/latest}"
    exit 0
fi
case "$url" in
    */releases/download/*) file="$FAKE_RELEASES/${url##*/releases/download/}" ;;
    *) file=/nonexistent ;;
esac
[ -f "$file" ] || { echo 'curl: (22) 404' >&2; exit 22; }
cp "$file" "$out"
"#,
        );
        Tmp(root)
    }

    fn command(root: &Path, program: &str) -> Command {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(root.join("bin")).chain(std::env::split_paths(&path));
        let mut command = Command::new(program);
        command
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("FAKE_RELEASES", root)
            .env_remove("YONK_VERSION")
            .env_remove("YONK_DOWNLOAD_URL");
        command
    }

    fn text(o: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    }

    fn install_sh(root: &Path, version: Option<&str>) -> Output {
        let mut c = command(root, "sh");
        c.arg(repo_root().join("install.sh"))
            .env("YONK_TARGET", TARGET)
            .env("YONK_INSTALL_DIR", root.join("installed"));
        if let Some(version) = version {
            c.env("YONK_VERSION", version);
        }
        c.output().unwrap()
    }

    #[test]
    fn install_sh_installs_a_named_beta_and_explains_that_latest_has_none() {
        let server = server("install");
        let root = &server.0;
        for latest in [None, Some("latest")] {
            let o = install_sh(root, latest);
            assert!(!o.status.success(), "{}", text(&o));
            for part in ["no stable release", "YONK_VERSION", "`version` input"] {
                assert!(text(&o).contains(part), "{latest:?}: {}", text(&o));
            }
            assert!(!root.join("installed/yonk").exists());
        }
        // A named version that does not exist is not about stable releases.
        let o = install_sh(root, Some("9.9.9"));
        assert!(!o.status.success(), "{}", text(&o));
        assert!(!text(&o).contains("no stable release"), "{}", text(&o));

        // What the three Actions that run install.sh pass by default.
        let o = install_sh(root, Some(&default_version("action/action.yml")));
        assert!(o.status.success(), "{}", text(&o));
        assert!(root.join("installed/yonk").exists());
    }

    /// `setup-yonk.sh resolve`, and `install` if that worked.
    fn setup_yonk(root: &Path, version: &str) -> Output {
        let script = repo_root().join("setup-action/setup-yonk.sh");
        let outputs = root.join("outputs");
        std::fs::write(&outputs, "").unwrap();
        let run = |step: &str, env: &[(&str, String)]| {
            command(root, "bash")
                .arg(&script)
                .arg(step)
                .env("RUNNER_OS", "Linux")
                .env("RUNNER_ARCH", "X64")
                .env("RUNNER_TEMP", root.join("temp"))
                .env("RUNNER_TOOL_CACHE", root.join("tools"))
                .env("GITHUB_OUTPUT", &outputs)
                .env("GITHUB_PATH", root.join("github_path"))
                .env("YONK_RELEASES_URL", "https://fake.example/releases")
                .envs(env.iter().map(|(k, v)| (k, v)))
                .output()
                .unwrap()
        };
        let resolved = run("resolve", &[("INPUT_VERSION", version.to_string())]);
        if !resolved.status.success() {
            return resolved;
        }
        let written = std::fs::read_to_string(&outputs).unwrap();
        let env: Vec<(&str, String)> = [
            ("YONK_ASSET", "asset"),
            ("YONK_BASE", "base"),
            ("YONK_DIR", "dir"),
            ("YONK_VERSION_RESOLVED", "version"),
        ]
        .map(|(name, key)| {
            let value = written
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{key}=")));
            (name, value.unwrap_or_default().to_string())
        })
        .to_vec();
        run("install", &env)
    }

    #[test]
    fn setup_yonk_installs_the_default_and_explains_that_latest_has_none() {
        let server = server("setup");
        let root = &server.0;
        let o = setup_yonk(root, "latest");
        assert!(!o.status.success(), "{}", text(&o));
        for part in ["no stable Yonk release", "`version` input"] {
            assert!(text(&o).contains(part), "{}", text(&o));
        }
        // It stops there, not on a later complaint about an empty version.
        assert!(!text(&o).contains("must be 'latest'"), "{}", text(&o));

        let version = default_version("setup-action/action.yml");
        for named in [version.clone(), format!("v{version}")] {
            let o = setup_yonk(root, &named);
            assert!(o.status.success(), "{}", text(&o));
            assert!(
                text(&o).contains(&format!("yonk {version}")),
                "{}",
                text(&o)
            );
        }
    }
}
