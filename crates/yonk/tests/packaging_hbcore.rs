//! Checks on the draft homebrew-core formula, `packaging/homebrew-core/yonk.rb`,
//! and its `update.sh`.
//!
//! Homebrew is not available on CI, so besides static checks the formula is
//! loaded by plain Ruby (preinstalled on GitHub's ubuntu runners) under a
//! small stand-in for Homebrew's `Formula` DSL: its `install` is recorded, not
//! run, and its `test do` block really runs against the yonk binary cargo
//! built for this test. `brew audit`, `brew style` and a real source build are
//! left to the submission steps in packaging/homebrew-core/README.md.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn formula() -> String {
    read(&repo_root().join("packaging/homebrew-core/yonk.rb"))
}

/// The version of crates/yonk/Cargo.toml, following `version.workspace = true`
/// to `[workspace.package]` in the root Cargo.toml.
fn crate_version() -> String {
    fn version_in(src: &str, section: &str) -> Option<String> {
        let mut inside = false;
        for line in src.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                inside = t == section;
                continue;
            }
            if inside {
                let Some(rest) = t.strip_prefix("version") else {
                    continue;
                };
                let rest = rest.trim_start();
                if let Some(v) = rest.strip_prefix('=') {
                    return Some(v.trim().trim_matches('"').to_string());
                }
                if rest.replace(' ', "") == ".workspace=true" {
                    return None;
                }
            }
        }
        None
    }
    version_in(
        &read(&repo_root().join("crates/yonk/Cargo.toml")),
        "[package]",
    )
    .or_else(|| {
        version_in(
            &read(&repo_root().join("Cargo.toml")),
            "[workspace.package]",
        )
    })
    .expect("no version for crates/yonk in Cargo.toml")
}

/// The string argument of a top-level `  key "value"` line of the formula.
fn stanza(src: &str, key: &str) -> Option<String> {
    let prefix = format!("  {key} \"");
    src.lines().find_map(|l| {
        let rest = l.strip_prefix(&prefix)?;
        Some(rest[..rest.find('"')?].to_string())
    })
}

/// The lines of the formula's `test do ... end` block.
fn test_block(src: &str) -> String {
    let start = src
        .find("\n  test do\n")
        .expect("formula has no `test do` block");
    let body = &src[start..];
    let end = body
        .find("\n  end\n")
        .expect("unterminated `test do` block");
    body[..end].to_string()
}

#[test]
fn version_and_url_match_crate_version() {
    let src = formula();
    let version = crate_version();
    assert_eq!(
        stanza(&src, "url").as_deref(),
        Some(format!("https://github.com/kaiserarg/yonk/archive/refs/tags/v{version}.tar.gz").as_str()),
        "the formula's url must be the source tarball of tag v{version}; run packaging/homebrew-core/update.sh"
    );
    // homebrew-core derives the version from the url; an explicit `version`
    // stanza is an audit failure, and would be a second place to drift.
    assert_eq!(stanza(&src, "version"), None, "drop the `version` stanza");
    let sha = stanza(&src, "sha256").expect("formula needs a sha256");
    assert!(
        sha.len() == 64
            && sha
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "sha256 must be 64 lowercase hex digits: {sha}"
    );
    assert_eq!(stanza(&src, "license").as_deref(), Some("Apache-2.0"));
    assert_eq!(
        stanza(&src, "homepage").as_deref(),
        Some("https://github.com/kaiserarg/yonk")
    );
}

#[test]
fn builds_from_source_with_cargo() {
    let src = formula();
    assert!(src.starts_with("class Yonk < Formula\n"));
    assert!(src.contains("\n  depends_on \"rust\" => :build\n"));
    assert!(
        src.contains(
            "\n    system \"cargo\", \"install\", *std_cargo_args(path: \"crates/yonk\")\n"
        ),
        "install must be `cargo install *std_cargo_args(path: \"crates/yonk\")`"
    );
    // A homebrew-core formula builds from source: no prebuilt release assets.
    assert!(!src.contains("releases/download"));
    assert!(!src.contains("bin.install"));
}

#[test]
fn test_block_runs_yonk_merge() {
    let block = test_block(&formula());
    assert!(
        block.contains("system bin/\"yonk\", \"merge\""),
        "the test block must run `yonk merge`:\n{block}"
    );
    assert!(
        block.contains("assert_match"),
        "the test block must check the merge result"
    );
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

    /// Copies the yonk binary that cargo built to `to`, to run it from there.
    ///
    /// Not `std::fs::copy`: that holds a writable fd on `to` in this
    /// multi-threaded test process, and a child that another test forks
    /// meanwhile inherits it until its own exec, so running `to` can fail with
    /// ETXTBSY ("Text file busy"). `cp` writes from its own short-lived process.
    /// Same fix as `copy_exe` in packaging_aur.rs.
    fn copy_exe(to: &Path) {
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
    }

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yonk-hbcore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Just enough of Homebrew's Formula DSL to load yonk.rb, record what
    /// `install` would run and run the `test do` block.
    ///   ruby harness.rb <formula.rb> install <prefix>
    ///   ruby harness.rb <formula.rb> test <prefix> <testpath>
    const HARNESS: &str = r##"
require "pathname"
require "fileutils"

class Formula
  class << self
    attr_reader :stanzas, :deps, :test_block
    def method_missing(name, *args, **_opts)
      (@stanzas ||= {})[name] = args.first
    end
    def respond_to_missing?(*) = true
    def depends_on(dep) = (@deps ||= []) << dep
    def test(&block) = (@test_block = block)
  end

  attr_reader :prefix, :testpath, :ran
  def initialize(prefix, testpath, record)
    @prefix = Pathname(prefix)
    @testpath = Pathname(testpath) if testpath
    @record = record
    @ran = []
  end
  def bin = prefix/"bin"
  def version = self.class.stanzas[:url][%r{/v([^/]+)\.tar\.gz\z}, 1]
  def std_cargo_args(path: ".") = ["--locked", "--root=#{prefix}", "--path=#{path}"]

  def generate_completions_from_executable(*args, **_opts)
    @ran << ["completions", *args.map(&:to_s)]
  end

  def system(*args)
    args = args.map(&:to_s)
    @ran << args
    return if @record
    Kernel.system(*args) or raise "command failed: #{args.join(" ")}"
  end
  def shell_output(cmd)
    out = `#{cmd}`
    raise "command failed: #{cmd}" unless $?.success?
    out
  end
  def assert_match(want, got)
    re = want.is_a?(Regexp) ? want : Regexp.new(Regexp.escape(want.to_s))
    raise "expected #{got.inspect} to match #{re.inspect}" unless re.match?(got)
  end
end

file, mode, prefix, testpath = ARGV
load file
klass = Formula.subclasses.first or abort "no Formula subclass in #{file}"
case mode
when "install"
  f = klass.new(prefix, nil, true)
  f.install
  f.ran.each { |args| puts args.join("\t") }
  puts "deps\t" + klass.deps.flat_map { |d| d.map { |k, v| "#{k}:#{v}" } }.join(",")
when "test"
  f = klass.new(prefix, testpath, false)
  Dir.chdir(testpath) { f.instance_exec(&klass.test_block) }
  f.ran.each { |args| puts args.join("\t") }
end
"##;

    /// Runs the harness, or returns None when Ruby is not installed.
    fn harness(dir: &Path, args: &[&str]) -> Option<Output> {
        let script = dir.join("harness.rb");
        std::fs::write(&script, HARNESS).unwrap();
        let formula = repo_root().join("packaging/homebrew-core/yonk.rb");
        match Command::new("ruby")
            .arg(&script)
            .arg(&formula)
            .args(args)
            .output()
        {
            Ok(out) => Some(out),
            Err(e) => {
                eprintln!("ruby not available ({e}); skipping (CI's ubuntu runners have it)");
                None
            }
        }
    }

    #[test]
    fn install_runs_cargo_install_for_the_cli_crate() {
        let dir = tempdir("install");
        let prefix = dir.join("prefix");
        let Some(out) = harness(&dir, &["install", prefix.to_str().unwrap()]) else {
            return;
        };
        ok(&out, "loading yonk.rb and recording install");
        let stdout = String::from_utf8(out.stdout).unwrap();
        let mut lines = stdout.lines();
        assert_eq!(
            lines.next(),
            Some(
                format!(
                    "cargo\tinstall\t--locked\t--root={}\t--path=crates/yonk",
                    prefix.display()
                )
                .as_str()
            )
        );
        // Bead yonk-ov4x: brew installs the completion scripts that
        // `yonk completions <shell>` prints.
        assert_eq!(
            lines.next(),
            Some(format!("completions\t{}/bin/yonk\tcompletions", prefix.display()).as_str())
        );
        assert_eq!(lines.next(), Some("deps\trust:build"));
        assert_eq!(lines.next(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_block_merges_with_the_built_yonk() {
        let dir = tempdir("test");
        let prefix = dir.join("prefix");
        let testpath = dir.join("testpath");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::create_dir_all(&testpath).unwrap();
        copy_exe(&prefix.join("bin/yonk"));
        let Some(out) = harness(
            &dir,
            &["test", prefix.to_str().unwrap(), testpath.to_str().unwrap()],
        ) else {
            return;
        };
        ok(&out, "the formula's test do block");
        let stdout = String::from_utf8(out.stdout).unwrap();
        let yonk = prefix.join("bin/yonk").display().to_string();
        assert!(
            stdout
                .lines()
                .any(|l| l.starts_with(&format!("{yonk}\tmerge\t"))),
            "the test block did not run `yonk merge`:\n{stdout}"
        );
        let merged = read(&testpath.join("out.py"));
        assert!(merged.contains("return 10") && merged.contains("return 20"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scratch copy of the formula, update.sh and Cargo.toml.
    fn scratch(name: &str) -> PathBuf {
        let dir = tempdir(name);
        let root = repo_root();
        std::fs::create_dir_all(dir.join("packaging/homebrew-core")).unwrap();
        std::fs::copy(root.join("Cargo.toml"), dir.join("Cargo.toml")).unwrap();
        for f in ["yonk.rb", "update.sh"] {
            std::fs::copy(
                root.join("packaging/homebrew-core").join(f),
                dir.join("packaging/homebrew-core").join(f),
            )
            .unwrap();
        }
        std::fs::write(dir.join("src.tar.gz"), "not really a tarball\n").unwrap();
        dir
    }

    fn update(dir: &Path, args: &[&str]) -> Output {
        Command::new("sh")
            .arg(dir.join("packaging/homebrew-core/update.sh"))
            .args(args)
            .current_dir(dir)
            .output()
            .expect("run sh")
    }

    #[test]
    fn update_script_sets_url_and_sha256() {
        let dir = scratch("update");
        let sha = {
            let out = Command::new("sh")
                .args([
                    "-c",
                    "sha256sum src.tar.gz 2>/dev/null || shasum -a 256 src.tar.gz",
                ])
                .current_dir(&dir)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()[..64].to_string()
        };
        let rb = dir.join("packaging/homebrew-core/yonk.rb");

        ok(&update(&dir, &["v9.8.7", "src.tar.gz"]), "update.sh v9.8.7");
        let src = read(&rb);
        assert_eq!(
            stanza(&src, "url").as_deref(),
            Some("https://github.com/kaiserarg/yonk/archive/refs/tags/v9.8.7.tar.gz")
        );
        assert_eq!(stanza(&src, "sha256"), Some(sha.clone()));
        // Only those two lines change.
        let before = formula();
        let changed: Vec<_> = before
            .lines()
            .zip(src.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert!(
            changed.len() <= 2,
            "update.sh changed more than url and sha256: {changed:?}"
        );
        assert_eq!(before.lines().count(), src.lines().count());

        ok(
            &update(&dir, &["", "src.tar.gz"]),
            "update.sh default version",
        );
        assert_eq!(
            stanza(&read(&rb), "url"),
            Some(format!(
                "https://github.com/kaiserarg/yonk/archive/refs/tags/v{}.tar.gz",
                crate_version()
            ))
        );

        let before = read(&rb);
        for args in [
            &["1.2.3; rm -rf /", "src.tar.gz"][..],
            &["1.2.3", "missing.tar.gz"][..],
        ] {
            let out = update(&dir, args);
            assert!(!out.status.success(), "update.sh {args:?} must fail");
            assert_eq!(read(&rb), before, "update.sh {args:?} changed the formula");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// shellcheck is preinstalled on GitHub's ubuntu runners; locally it runs
    /// only when installed.
    #[test]
    fn shellcheck_update_script() {
        let Ok(out) = Command::new("shellcheck")
            .args(["-s", "sh"])
            .arg(repo_root().join("packaging/homebrew-core/update.sh"))
            .output()
        else {
            eprintln!("shellcheck not found on PATH; skipping (CI runs it)");
            return;
        };
        ok(&out, "shellcheck update.sh");
    }
}
