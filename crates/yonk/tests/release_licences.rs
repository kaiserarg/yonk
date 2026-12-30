//! Release files carry LICENSE and THIRD_PARTY_LICENSES.txt: runs
//! `.github/scripts/third_party_licences.py` on this repository's lockfile and
//! `wheel_licences.py` on a small wheel, and checks the release workflows.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

#[cfg(unix)]
fn run(program: &str, args: &[&str]) -> std::process::Output {
    std::process::Command::new(program)
        .args(args)
        .current_dir(root())
        .output()
        .unwrap_or_else(|e| panic!("run {program}: {e}"))
}

#[cfg(unix)]
#[test]
fn licences_name_every_linked_crate() {
    let dir = test_support::TempDir::new("licences");
    let out = dir.path().join("THIRD_PARTY_LICENSES.txt");
    let script = ".github/scripts/third_party_licences.py";
    let made = run("python3", &[script, "--out", out.to_str().unwrap()]);
    assert!(made.status.success(), "{made:?}");
    let text = std::fs::read_to_string(&out).unwrap();

    let tree = run(
        "cargo",
        &[
            "tree",
            "--locked",
            "-p",
            "yonk",
            "-e",
            "normal,no-proc-macro",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
    );
    assert!(tree.status.success(), "{tree:?}");
    let mut crates = 0;
    for line in String::from_utf8(tree.stdout).unwrap().lines() {
        let mut words = line.split_whitespace();
        let (Some(name), Some(version)) = (words.next(), words.next()) else {
            continue;
        };
        // Our own crates are under LICENSE.
        if name.starts_with("yonk") {
            continue;
        }
        let label = format!("{name} {}", version.trim_start_matches('v'));
        assert!(
            text.contains(&format!("\n  {label}  (")),
            "{label} is not listed"
        );
        assert!(
            text.contains(&format!("Used by: {label} (")),
            "{label} has no text"
        );
        crates += 1;
    }
    assert!(crates > 30, "cargo tree printed only {crates} crates");
    // Linked on other release targets than this one, and texts from the list.
    for name in [
        "block2",
        "windows-sys",
        "tree-sitter-java",
        "tree-sitter-typescript",
    ] {
        assert!(text.contains(&format!("Used by: {name} ")), "{name}");
    }
    // Equal texts are written once: far fewer blocks than licence files.
    let users = text.matches("\nUsed by: ").count();
    let blocks = text.matches(&format!("{}\n\n", "=".repeat(78))).count();
    assert!(
        blocks > 0 && blocks * 2 < users,
        "{blocks} texts for {users} files"
    );
    // The same lockfile gives the same bytes.
    let again = run("python3", &[script, "--out", out.to_str().unwrap()]);
    assert!(again.status.success(), "{again:?}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);
}

#[cfg(unix)]
#[test]
fn a_crate_without_a_licence_text_fails() {
    let dir = test_support::TempDir::new("licences-missing");
    let out = dir.path().join("out.txt");
    let sources = dir.path().join("sources.json");
    let go = |json: &str| {
        std::fs::write(&sources, json).unwrap();
        let made = run(
            "python3",
            &[
                ".github/scripts/third_party_licences.py",
                "--out",
                out.to_str().unwrap(),
                "--sources",
                sources.to_str().unwrap(),
            ],
        );
        assert!(!made.status.success(), "{made:?}");
        assert!(!out.exists(), "a partial file was written");
        String::from_utf8(made.stderr).unwrap()
    };
    let said = go("{}");
    for name in ["tree-sitter-java", "tree-sitter-typescript"] {
        assert!(said.contains(&format!("licences: {name} ")), "{said}");
    }
    // A listed text is for the licence it was checked against.
    let said = go(r#"{"tree-sitter-java": {"license": "GPL-3.0", "file": "x", "from": "x"}}"#);
    assert!(said.contains("check its text again"), "{said}");
}

#[cfg(unix)]
#[test]
fn wheels_get_the_licences_and_a_matching_record() {
    let dir = test_support::TempDir::new("wheel-licences");
    let check = r##"
import base64, hashlib, pathlib, subprocess, sys, zipfile
work, script = pathlib.Path(sys.argv[1]), sys.argv[2]
wheel = work / "p-1-py3-none-any.whl"
with zipfile.ZipFile(wheel, "w") as z:
    exe = zipfile.ZipInfo("p-1.data/scripts/p")
    exe.external_attr = 0o100755 << 16
    z.writestr(exe, "#!/bin/sh\n")
    z.writestr("p-1.dist-info/RECORD", "p-1.data/scripts/p,sha256=x,10\np-1.dist-info/RECORD,,\n")
(work / "LICENSE").write_text("ours\n")
subprocess.run([sys.executable, script, "--out-dir", str(work / "out"),
                "--file", str(work / "LICENSE"), str(wheel)], check=True, capture_output=True)
with zipfile.ZipFile(work / "out" / wheel.name) as z:
    assert z.read("p-1.dist-info/licenses/LICENSE") == b"ours\n"
    assert z.getinfo("p-1.data/scripts/p").external_attr >> 16 == 0o100755
    digest = base64.urlsafe_b64encode(hashlib.sha256(b"ours\n").digest()).rstrip(b"=").decode()
    rows = z.read("p-1.dist-info/RECORD").decode().splitlines()
    assert f"p-1.dist-info/licenses/LICENSE,sha256={digest},5" in rows, rows
    assert len(rows) == 3 and len(z.namelist()) == 3, (rows, z.namelist())
"##;
    let script = root().join(".github/scripts/wheel_licences.py");
    let made = run(
        "python3",
        &[
            "-c",
            check,
            dir.path().to_str().unwrap(),
            script.to_str().unwrap(),
        ],
    );
    assert!(made.status.success(), "{made:?}");
}

#[test]
fn every_release_channel_adds_the_licences() {
    let release = read(".github/workflows/release.yml");
    for needle in [
        "--out stage/THIRD_PARTY_LICENSES.txt",
        r#"tar -C stage -czf "dist/${asset}" yonk LICENSE THIRD_PARTY_LICENSES.txt"#,
        r#"7z a -tzip "../dist/${asset}" yonk.exe LICENSE THIRD_PARTY_LICENSES.txt"#,
        "--third-party bins/THIRD_PARTY_LICENSES.txt",
        "--out npm-node-licences/THIRD_PARTY_LICENSES.txt",
        "--third-party npm-node-licences/THIRD_PARTY_LICENSES.txt",
        r#"-C "$dir" yonk LICENSE THIRD_PARTY_LICENSES.txt"#,
        "wheel_licences.py --out-dir packaging/pypi/dist",
    ] {
        assert!(release.contains(needle), "release.yml lacks `{needle}`");
    }
    assert!(read(".github/workflows/pypi.yml").contains("wheel_licences.py --out-dir dist"));
    for dockerfile in ["packaging/docker/Dockerfile", "packaging/runner/Dockerfile"] {
        let text = read(dockerfile);
        assert!(text.contains("/usr/share/doc/yonk/"), "{dockerfile}");
        assert!(text.contains("THIRD_PARTY_LICENSES.txt"), "{dockerfile}");
    }
}
