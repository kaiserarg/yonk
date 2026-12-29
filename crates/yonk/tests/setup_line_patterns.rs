//! The files `yonk setup` routes to Yonk although it has no merge of its own
//! for them yet (bead yonk-cw5k9.15): `*.txt`, `*.prisma`, `.env.example`,
//! `*.yml` and `*.yaml`. A real `git merge` calls the driver for each and ends
//! as it does in a repository without Yonk. Local git only, no network.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A temp git repo with an isolated config, removed on drop.
struct Repo {
    root: PathBuf,
    dir: PathBuf,
    path_env: OsString,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Repo {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("yonk-lines-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join("gitconfig"), "").unwrap();
        // The merge driver runs `yonk` from PATH: the built binary.
        let bin = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let r = Repo {
            root,
            dir,
            path_env: std::env::join_paths(paths).unwrap(),
        };
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", &self.path_env)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git(&self, args: &[&str]) {
        let out = self.cmd("git").args(args).output().expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
    }

    fn setup(&self) {
        let out = self
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .arg("setup")
            .output()
            .expect("run yonk");
        assert!(out.status.success(), "{}", text(&out.stderr));
    }

    fn commit(&self, files: &[(&str, &[u8])]) {
        for (path, body) in files {
            let p = self.dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "--allow-empty", "-m", "c"]);
    }

    /// Commit base, then each side on its own branch, and merge theirs into
    /// ours with git's command trace on stderr.
    fn merge(&self, path: &str, [base, ours, theirs]: [&[u8]; 3]) -> Merged {
        self.commit(&[(path, base)]);
        self.git(&["checkout", "-q", "-b", "theirs"]);
        self.commit(&[(path, theirs)]);
        self.git(&["checkout", "-q", "main"]);
        self.commit(&[(path, ours)]);
        let out: Output = self
            .cmd("git")
            .env("GIT_TRACE", "1")
            .args(["merge", "--no-edit", "theirs"])
            .output()
            .expect("run git merge");
        Merged {
            code: out.status.code(),
            file: blank_labels(&std::fs::read(self.dir.join(path)).unwrap()),
            called_yonk: text(&out.stderr).contains("yonk merge"),
        }
    }
}

struct Merged {
    code: Option<i32>,
    file: Vec<u8>,
    called_yonk: bool,
}

/// `file` without the labels after the conflict markers: git names commits,
/// Yonk its own sides.
fn blank_labels(file: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in file.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"<<<<<<< ") || line.starts_with(b">>>>>>> ") {
            out.extend_from_slice(&line[..7]);
            out.push(b'\n');
        } else {
            out.extend_from_slice(line);
        }
    }
    out
}

/// A file with a line each side can change: the first, the last, or both the
/// same one. No line is sorted or added, where Yonk differs on purpose.
struct Sample {
    path: &'static str,
    base: &'static str,
    /// The line both sides change in the conflicted merge.
    first: &'static str,
    /// The line theirs changes in the clean merge.
    last: &'static str,
}

const SAMPLES: [Sample; 5] = [
    Sample {
        path: "docs/notes.txt",
        base: "Welcome to the notes.\n\nThey say how to start.\nAnd then more.\n\nBye for now.\n",
        first: "Welcome to the notes.",
        last: "Bye for now.",
    },
    Sample {
        path: "db/schema.prisma",
        base: "model User {\n  id Int @id\n  name String\n  bio String\n  age Int\n}\n",
        first: "  id Int @id",
        last: "  age Int",
    },
    Sample {
        path: "web/.env.example",
        base: "PORT=80\nHOST=localhost\n# database\nDB=main\nUSER=app\n",
        first: "PORT=80",
        last: "USER=app",
    },
    Sample {
        path: "conf/app.yml",
        base: "port: 80\nhost: localhost\ndb:\n  name: main\n  user: app\n",
        first: "port: 80",
        last: "  user: app",
    },
    Sample {
        path: "conf/app.yaml",
        base: "port: 80\nhost: localhost\ndb:\n  name: main\n  user: app\n",
        first: "port: 80",
        last: "  user: app",
    },
];

impl Sample {
    fn change(&self, line: &str, suffix: &str) -> String {
        assert_eq!(self.base.matches(line).count(), 1, "{}: {line}", self.path);
        self.base.replace(line, &format!("{line}{suffix}"))
    }
}

/// Merge in a plain repository and after `yonk setup`, in both side orders:
/// the same exit code and bytes, and only the second runs Yonk.
fn same_as_git(name: &str, path: &str, base: &[u8], sides: [&[u8]; 2], clean: bool) {
    for (order, [ours, theirs]) in [sides, [sides[1], sides[0]]].into_iter().enumerate() {
        let at = format!("{path} clean={clean} order {order}");
        let versions = [base, ours, theirs];
        let git = Repo::new(&format!("{name}-{order}-git")).merge(path, versions);
        assert_eq!(git.code, Some(i32::from(!clean)), "{at}");
        assert!(!git.called_yonk, "{at}");
        let repo = Repo::new(&format!("{name}-{order}-yonk"));
        repo.setup();
        let yonk = repo.merge(path, versions);
        assert!(yonk.called_yonk, "{at}");
        assert_eq!(yonk.code, git.code, "{at}");
        assert_eq!(text(&yonk.file), text(&git.file), "{at}");
        assert_eq!(yonk.file, git.file, "{at}");
    }
}

#[test]
fn clean_merges_are_gits() {
    for (i, s) in SAMPLES.iter().enumerate() {
        let (a, b) = (s.change(s.first, "1"), s.change(s.last, "2"));
        let sides = [a.as_bytes(), b.as_bytes()];
        same_as_git(
            &format!("clean{i}"),
            s.path,
            s.base.as_bytes(),
            sides,
            true,
        );
    }
}

#[test]
fn conflicts_are_gits() {
    for (i, s) in SAMPLES.iter().enumerate() {
        let (a, b) = (s.change(s.first, "1"), s.change(s.first, "2"));
        let sides = [a.as_bytes(), b.as_bytes()];
        same_as_git(
            &format!("clash{i}"),
            s.path,
            s.base.as_bytes(),
            sides,
            false,
        );
    }
}

/// `*.txt` and YAML files are not always UTF-8 or LF.
#[test]
fn other_encodings_and_line_endings_merge_as_git_does() {
    let base = b"caf\xe9\r\ntwo\r\nthree\r\nfour\r\n";
    let first = b"caf\xe9 1\r\ntwo\r\nthree\r\nfour\r\n";
    let other = b"caf\xe9 2\r\ntwo\r\nthree\r\nfour\r\n";
    let last = b"caf\xe9\r\ntwo\r\nthree\r\nfour 2\r\n";
    for (i, path) in ["latin.txt", "latin.yml"].into_iter().enumerate() {
        same_as_git(&format!("latin{i}"), path, base, [first, last], true);
        same_as_git(&format!("latin-x{i}"), path, base, [first, other], false);
    }
}

/// The repository's own `merge=` attribute still decides after `yonk setup`.
#[test]
fn the_repos_own_attribute_wins() {
    let versions = [&b"a\nb\n"[..], b"a1\nb\n", b"a2\nb\n"];
    for (i, (attribute, path, code, want)) in [
        ("*.txt merge=union", "notes.txt", 0, "a1\na2\nb\n"),
        ("*.yml -merge", "app.yml", 1, "a1\nb\n"),
        (".env.example merge=union", ".env.example", 0, "a1\na2\nb\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let repo = Repo::new(&format!("own{i}"));
        repo.commit(&[(".gitattributes", format!("{attribute}\n").as_bytes())]);
        repo.setup();
        let got = repo.merge(path, versions);
        assert!(!got.called_yonk, "{attribute}");
        assert_eq!(got.code, Some(code), "{attribute}");
        assert_eq!(text(&got.file), want, "{attribute}");
    }
}
