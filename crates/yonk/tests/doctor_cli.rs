//! `yonk doctor` against the built binary in temp git repos, with an isolated
//! HOME and global git config so the developer's own setup never leaks in.
//! No network: only local `git init` / `git config`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "yonk-doctor-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repo")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        let s = Sandbox { root };
        let out = s.cmd("git").args(["init", "-q"]).output().unwrap();
        assert!(out.status.success(), "git init failed");
        s
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// A command run in the repo with the sandboxed environment; `yonk`'s
    /// directory comes first on PATH so a driver of plain `yonk` resolves.
    fn cmd(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let home = self.root.join("home");
        let bin_dir = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin_dir.to_path_buf()];
        if let Some(p) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&p));
        }
        let mut c = Command::new(program);
        c.current_dir(self.repo())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", &self.root)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env_remove("JJ_CONFIG")
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        c
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    }

    fn setup(&self) {
        let out = self.yonk(&["setup"]);
        assert!(out.status.success(), "yonk setup failed: {out:?}");
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.repo().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A `yonk` shell script outside the repo with the given body and mode.
    #[cfg(unix)]
    fn fake_yonk(&self, body: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.root.join("fakebin");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("yonk");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.repo().join(rel)).unwrap_or_default()
    }

    /// `yonk doctor --json`: (exit code, the `checks` array).
    fn doctor_json(&self) -> (i32, Vec<Value>) {
        let out = self.yonk(&["doctor", "--json"]);
        let text = String::from_utf8_lossy(&out.stdout);
        let v: Value = serde_json::from_str(text.trim()).unwrap_or_else(|e| {
            panic!("doctor --json is not JSON ({e}): {text}");
        });
        assert_eq!(v["schema"], "yonk/doctor", "{v}");
        assert_eq!(v["schema_version"], 1, "{v}");
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["checks", "schema", "schema_version"], "{v}");
        let arr = v["checks"].as_array().expect("a `checks` array").clone();
        (out.status.code().unwrap_or(-1), arr)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn find<'a>(checks: &'a [Value], name: &str) -> &'a Value {
    checks
        .iter()
        .find(|c| c["check"] == name)
        .unwrap_or_else(|| panic!("no `{name}` check in {checks:?}"))
}

/// What each scenario expects: exit code and (check, status, detail/fix substrings).
struct Case {
    name: &'static str,
    prepare: fn(&Sandbox),
    exit: i32,
    expect: &'static [(&'static str, &'static str, &'static [&'static str])],
}

fn stale_global(s: &Sandbox) {
    assert!(s.yonk(&["setup", "--global"]).status.success());
    let path = s.root.join("home/.config/git/attributes");
    let block = std::fs::read_to_string(&path).unwrap();
    std::fs::write(path, format!("package-lock.json -merge\n{block}")).unwrap();
}

const CASES: &[Case] = &[
    Case {
        name: "fresh repo",
        prepare: |_| {},
        exit: 1,
        expect: &[
            ("git-repo", "ok", &[]),
            ("driver", "fail", &["not set", "yonk setup"]),
            ("attributes", "fail", &["*.ts", "*.go", "yonk setup"]),
            ("jj", "ok", &["skipped"]),
        ],
    },
    Case {
        name: "after yonk setup",
        prepare: |s| s.setup(),
        exit: 0,
        expect: &[
            ("git-repo", "ok", &[]),
            ("driver", "ok", &["yonk merge", "installed by `yonk setup`"]),
            ("attributes", "ok", &[]),
            ("version", "ok", &[env!("CARGO_PKG_VERSION")]),
            ("jj", "ok", &[]),
        ],
    },
    Case {
        name: "after yonk init",
        prepare: |s| {
            let out = s.yonk(&["init"]);
            assert!(out.status.success(), "yonk init failed: {out:?}");
        },
        exit: 0,
        expect: &[
            ("driver", "ok", &["yonk merge", "installed by `yonk init`"]),
            ("attributes", "ok", &[]),
        ],
    },
    Case {
        name: "attributes missing one extension",
        prepare: |s| {
            s.setup();
            let text = s.read(".gitattributes").replace("*.py merge=yonk\n", "");
            s.write(".gitattributes", &text);
        },
        exit: 0,
        expect: &[
            ("driver", "ok", &[]),
            ("attributes", "warn", &["*.py", "yonk setup"]),
        ],
    },
    Case {
        name: "extension overridden by a later line",
        prepare: |s| {
            s.setup();
            let text = format!("{}*.go merge=text\n", s.read(".gitattributes"));
            s.write(".gitattributes", &text);
        },
        exit: 0,
        expect: &[("attributes", "warn", &["overridden", "*.go (merge=text)"])],
    },
    Case {
        // Bead yonk-saz0: a block written before the repo's `-merge` line
        // (or by a yonk before yonk-9m6a) does not repeat it, so Yonk still
        // merges package-lock.json until `yonk setup` is re-run.
        name: "stale block under the repo's own -merge line",
        prepare: |s| {
            s.setup();
            let text = format!("package-lock.json -merge\n{}", s.read(".gitattributes"));
            s.write(".gitattributes", &text);
        },
        exit: 0,
        expect: &[(
            "attributes",
            "warn",
            &["stale", "package-lock.json -merge", "rerun `yonk setup`"],
        )],
    },
    Case {
        name: "re-running setup refreshes a stale block",
        prepare: |s| {
            s.setup();
            let text = format!("package-lock.json -merge\n{}", s.read(".gitattributes"));
            s.write(".gitattributes", &text);
            s.setup();
        },
        exit: 0,
        expect: &[("attributes", "ok", &["all MVP extensions"])],
    },
    Case {
        name: "a -merge line after the block is not stale",
        prepare: |s| {
            s.setup();
            let text = format!("{}package-lock.json -merge\n", s.read(".gitattributes"));
            s.write(".gitattributes", &text);
        },
        exit: 0,
        expect: &[("attributes", "ok", &[])],
    },
    Case {
        name: "info/attributes counts",
        prepare: |s| {
            s.setup();
            let text = s.read(".gitattributes");
            std::fs::remove_file(s.repo().join(".gitattributes")).unwrap();
            s.write(".git/info/attributes", &text);
        },
        exit: 0,
        expect: &[("attributes", "ok", &[])],
    },
    Case {
        name: "info block overrides a root exclusion",
        prepare: |s| {
            s.setup();
            s.write(".git/info/attributes", &s.read(".gitattributes"));
            s.write(".gitattributes", "package-lock.json -merge\n");
        },
        exit: 0,
        expect: &[(
            "attributes",
            "warn",
            &[
                "stale",
                "info/attributes",
                "package-lock.json -merge",
                "update or remove",
            ],
        )],
    },
    Case {
        name: "stale global block",
        prepare: stale_global,
        exit: 0,
        expect: &[("attributes", "warn", &["stale", "yonk setup --global"])],
    },
    Case {
        name: "global setup repairs stale block",
        prepare: |s| {
            stale_global(s);
            assert!(s.yonk(&["setup", "--global"]).status.success());
        },
        exit: 0,
        expect: &[("attributes", "ok", &[])],
    },
    Case {
        name: "configured global attributes",
        prepare: |s| {
            s.setup();
            s.git(&[
                "config",
                "--global",
                "core.attributesFile",
                "~/custom-attrs",
            ]);
            s.write(
                "../home/custom-attrs",
                &format!("package-lock.json -merge\n{}", s.read(".gitattributes")),
            );
        },
        exit: 0,
        expect: &[("attributes", "warn", &["stale", "home/custom-attrs"])],
    },
    Case {
        name: "non UTF-8 global attributes",
        prepare: |s| {
            s.setup();
            s.git(&[
                "config",
                "--global",
                "core.attributesFile",
                "~/custom-attrs",
            ]);
            std::fs::write(s.root.join("home/custom-attrs"), [0xff]).unwrap();
        },
        exit: 0,
        expect: &[("attributes", "ok", &[])],
    },
    Case {
        name: "driver points at a missing binary",
        prepare: |s| {
            s.setup();
            s.git(&[
                "config",
                "merge.yonk.driver",
                "/nonexistent/dir/yonk merge --marker-size %L %O %A %B %P",
            ]);
        },
        exit: 1,
        expect: &[
            (
                "driver",
                "fail",
                &["/nonexistent/dir/yonk", "does not exist"],
            ),
            ("attributes", "ok", &[]),
        ],
    },
    #[cfg(unix)]
    Case {
        name: "driver binary is not executable",
        prepare: |s| {
            s.setup();
            let bin = s.fake_yonk("echo 'yonk 0.0.0'", 0o644);
            s.git(&[
                "config",
                "merge.yonk.driver",
                &format!("{} merge %O %A %B", bin.display()),
            ]);
        },
        exit: 1,
        expect: &[("driver", "fail", &["not executable", "chmod +x"])],
    },
    #[cfg(unix)]
    Case {
        name: "driver --version hangs",
        prepare: |s| {
            s.setup();
            let bin = s.fake_yonk("sleep 60", 0o755);
            s.git(&[
                "config",
                "merge.yonk.driver",
                &format!("{} merge %O %A %B", bin.display()),
            ]);
        },
        exit: 0,
        expect: &[
            ("driver", "ok", &[]),
            (
                "version",
                "warn",
                &["did not finish within 5s", "reinstall yonk"],
            ),
        ],
    },
    Case {
        name: "jj repo without the merge tool",
        prepare: |s| {
            s.setup();
            std::fs::create_dir_all(s.repo().join(".jj/repo")).unwrap();
        },
        exit: 0,
        expect: &[("jj", "warn", &["merge-tools.yonk", "yonk setup --jj"])],
    },
    Case {
        name: "jj repo with the merge tool",
        prepare: |s| {
            s.setup();
            s.write(
                ".jj/repo/config.toml",
                "[merge-tools.yonk]\nprogram = \"yonk\"\n",
            );
        },
        exit: 0,
        expect: &[("jj", "ok", &["config.toml"])],
    },
];

#[test]
fn stale_blocks_and_fixes_follow_file_order() {
    let s = Sandbox::new("multiple");
    stale_global(&s);
    s.setup();
    let stale = format!("package-lock.json -merge\n{}", s.read(".gitattributes"));
    s.write(".gitattributes", &stale);
    s.write(".git/info/attributes", &stale);
    let (_, checks) = s.doctor_json();
    let attrs = find(&checks, "attributes");
    let detail = attrs["detail"].as_str().unwrap();
    assert_eq!(detail.matches("is stale").count(), 3, "{detail}");
    assert!(detail.find(".gitattributes").unwrap() < detail.find("info/attributes").unwrap());
    assert!(detail.find("info/attributes").unwrap() < detail.find("git/attributes").unwrap());
    let fix = attrs["fix"].as_str().unwrap();
    assert!(
        fix.starts_with("rerun `yonk setup`; update or remove"),
        "{fix}"
    );
    assert!(fix.ends_with("; rerun `yonk setup --global`"), "{fix}");
}

#[test]
fn global_alias_of_repo_attributes_is_reported_once() {
    let s = Sandbox::new("alias");
    s.setup();
    s.git(&[
        "config",
        "--global",
        "core.attributesFile",
        "../repo/.gitattributes",
    ]);
    s.write(
        ".gitattributes",
        &format!("package-lock.json -merge\n{}", s.read(".gitattributes")),
    );
    let (_, checks) = s.doctor_json();
    let detail = find(&checks, "attributes")["detail"].as_str().unwrap();
    assert_eq!(detail.matches("is stale").count(), 1, "{detail}");
}

#[test]
fn doctor_scenarios() {
    for case in CASES {
        let s = Sandbox::new("case");
        (case.prepare)(&s);
        let (code, checks) = s.doctor_json();
        assert_eq!(code, case.exit, "{}: exit code; {checks:#?}", case.name);
        for (check, status, needles) in case.expect {
            let c = find(&checks, check);
            assert_eq!(c["status"], *status, "{}: {check} -> {c}", case.name);
            let text = format!("{} {}", c["detail"], c["fix"]);
            for n in *needles {
                assert!(text.contains(n), "{}: {check} lacks {n:?}: {c}", case.name);
            }
        }
    }
}

#[test]
fn json_is_an_envelope_with_a_stable_checks_array() {
    for prepare in [(|_: &Sandbox| {}) as fn(&Sandbox), |s: &Sandbox| s.setup()] {
        let s = Sandbox::new("json");
        prepare(&s);
        let (_, checks) = s.doctor_json();
        let names: Vec<&str> = checks
            .iter()
            .map(|c| c["check"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["git-repo", "driver", "attributes", "version", "jj"]);
        for c in &checks {
            let obj = c.as_object().unwrap();
            let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["check", "detail", "fix", "status"], "{c}");
            let status = c["status"].as_str().unwrap();
            assert!(["ok", "warn", "fail"].contains(&status), "{c}");
            assert!(c["detail"].is_string(), "{c}");
            // ok checks have no fix; anything else has a one-line fix.
            if status == "ok" {
                assert!(c["fix"].is_null(), "{c}");
            } else {
                let fix = c["fix"].as_str().unwrap();
                assert!(!fix.is_empty() && !fix.contains('\n'), "{c}");
            }
        }
    }
}

#[test]
fn text_output_lists_each_check_and_fix() {
    let s = Sandbox::new("text");
    let out = s.yonk(&["doctor"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("fail  driver"), "{text}");
    assert!(text.contains("fix: run `yonk setup`"), "{text}");
    assert!(text.contains("failed"), "{text}");

    s.setup();
    let out = s.yonk(&["doctor"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("0 failed, 0 warnings"), "{text}");
}

#[test]
fn outside_a_repo_fails_without_panicking() {
    let s = Sandbox::new("outside");
    std::fs::remove_dir_all(s.repo().join(".git")).unwrap();
    let (code, checks) = s.doctor_json();
    assert_eq!(code, 1);
    assert_eq!(find(&checks, "git-repo")["status"], "fail");
    assert_eq!(find(&checks, "attributes")["status"], "fail");
}
