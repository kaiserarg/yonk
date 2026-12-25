use super::trace::Access;
use super::*;

/// A scratch repository with its own home and temporary directory.
struct Repo {
    base: PathBuf,
    scope: Scope,
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let base = std::env::temp_dir().join(format!("yonk-reuse-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for d in ["repo", "home", "tmp"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = fs::canonicalize(&base).unwrap();
        let scope = Scope {
            root: base.join("repo"),
            home: Some(base.join("home")),
            temp: base.join("tmp"),
            sources: BTreeSet::new(),
            scratch: Vec::new(),
            ignore: Vec::new(),
        };
        Repo { base, scope }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.scope.root.join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn read(&self, rels: &[&str]) -> Trace {
        let mut t = Trace::default();
        for r in rels {
            t.inputs.insert(self.path(r), Access::default());
        }
        t
    }

    fn pass(&self, t: &Trace) -> Result<Pass, Refusal> {
        Pass::from_trace(t, &self.scope, &run())
    }

    fn changed(&self, pass: &Pass) -> Vec<String> {
        pass.check(&mut Files::new(&self.scope), 50)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// A run that started after every file was written.
fn run() -> Run {
    Run {
        started: SystemTime::now() + Duration::from_secs(60),
        seconds: 1.5,
        commit: None,
        allow_network: false,
    }
}

#[test]
fn a_pass_holds_until_something_it_read_changes() {
    let r = Repo::new("holds");
    r.write("a.txt", "one");
    r.write("other.txt", "x");
    let mut t = r.read(&["a.txt", "gone.txt"]);
    t.inputs.get_mut(&r.path("gone.txt")).unwrap().missing = true;
    let pass = r.pass(&t).unwrap();

    r.write("other.txt", "y");
    assert!(r.changed(&pass).is_empty(), "a file it never read");
    // Same bytes, new timestamp.
    r.write("a.txt", "one");
    assert!(r.changed(&pass).is_empty());
    r.write("a.txt", "two");
    assert_eq!(r.changed(&pass), ["a.txt"]);
    r.write("a.txt", "one");
    r.write("gone.txt", "");
    assert_eq!(r.changed(&pass), ["gone.txt"]);
}

#[test]
fn listings_see_new_names_but_not_caches_or_own_files() {
    let r = Repo::new("names");
    r.write("tests/a.py", "");
    let mut t = r.read(&["tests"]);
    t.inputs.get_mut(&r.path("tests")).unwrap().listed = true;
    let pass = r.pass(&t).unwrap();
    r.write("tests/a.py", "changed, but only the name was read");
    r.write("tests/__pycache__/a.pyc", "x");
    assert!(r.changed(&pass).is_empty());
    r.write("tests/b.py", "");
    assert_eq!(r.changed(&pass), ["tests"]);
}

#[cfg(unix)]
#[test]
fn links_and_permissions_count() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let r = Repo::new("links");
    r.write("one", "same");
    r.write("two", "same");
    r.write("run.sh", "#!/bin/sh\n");
    symlink("one", r.path("link")).unwrap();
    symlink("loop", r.path("loop")).unwrap();
    let pass = r.pass(&r.read(&["link", "run.sh", "loop"])).unwrap();
    assert!(r.changed(&pass).is_empty());
    fs::remove_file(r.path("link")).unwrap();
    symlink("two", r.path("link")).unwrap();
    assert_eq!(r.changed(&pass), ["link"]);
    fs::remove_file(r.path("link")).unwrap();
    symlink("one", r.path("link")).unwrap();
    r.write("one", "different");
    assert_eq!(r.changed(&pass), ["link"]);
    r.write("one", "same");
    fs::set_permissions(r.path("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r.changed(&pass), ["run.sh"]);
}

#[test]
fn a_scripts_interpreter_is_an_input() {
    let r = Repo::new("shebang");
    let interp = r.path("bin/interp");
    r.write("bin/interp", "v1");
    r.write("run", &format!("#!{} -x\nbody\n", interp.display()));
    let mut t = r.read(&["run"]);
    t.executed.insert(r.path("run"));
    let pass = r.pass(&t).unwrap();
    r.write("bin/interp", "v2");
    assert_eq!(r.changed(&pass), ["bin/interp"]);
}

#[test]
fn runs_that_cannot_be_repeated_by_skipping_are_refused() {
    let r = Repo::new("refuse");
    r.write("in.txt", "1");
    r.write("dist/out.js", "1");
    r.write("target/debug/x", "1");
    let base = || r.read(&["in.txt"]);

    let mut t = base();
    t.problems.insert("it uses io_uring".into());
    assert!(matches!(r.pass(&t), Err(Refusal::Untraceable(_))));

    let mut t = base();
    t.network.insert("10.0.0.1:443".into());
    assert!(matches!(r.pass(&t), Err(Refusal::Network(_))));
    let allowed = Run {
        allow_network: true,
        ..run()
    };
    assert!(Pass::from_trace(&t, &r.scope, &allowed).is_ok());

    let mut t = base();
    t.written.insert(r.path("dist/out.js"));
    assert_eq!(
        r.pass(&t),
        Err(Refusal::LeftFiles(vec!["dist/out.js".into()]))
    );
    let mut scope = r.scope.clone();
    scope.scratch.push("dist".into());
    assert!(Pass::from_trace(&t, &scope, &run()).is_ok());

    // Files it cleaned up and a build directory are fine.
    let mut t = base();
    t.written.insert(r.path("gone.tmp"));
    t.written.insert(r.path("target/debug/x"));
    assert!(r.pass(&t).is_ok());
    let tmp = r.scope.temp.join("left");
    fs::write(&tmp, "").unwrap();
    t.written.insert(tmp);
    assert!(matches!(r.pass(&t), Err(Refusal::LeftFiles(_))));

    let mut t = base();
    t.removed.insert(r.path("old.txt"));
    assert!(matches!(r.pass(&t), Err(Refusal::Removed(_))));

    // An input written while the command ran.
    let early = Run {
        started: SystemTime::now() - Duration::from_secs(60),
        ..run()
    };
    assert!(matches!(
        Pass::from_trace(&base(), &r.scope, &early),
        Err(Refusal::Changed(paths)) if paths.contains(&"in.txt".to_string())
    ));
    // One that was missing at first, and not made by the command.
    let mut t = r.read(&["in.txt"]);
    t.inputs.get_mut(&r.path("in.txt")).unwrap().missing = true;
    assert!(matches!(r.pass(&t), Err(Refusal::Changed(_))));
}

#[test]
fn scratch_is_not_an_input_unless_it_is_executed() {
    let r = Repo::new("scratch");
    r.write("target/debug/data", "1");
    r.write("target/debug/tool", "1");
    r.write("node_modules/.cache/x", "1");
    r.write("node_modules/dep/index.js", "1");
    let mut t = r.read(&[
        "target/debug/data",
        "target/debug/tool",
        "node_modules/.cache/x",
        "node_modules/dep/index.js",
    ]);
    t.inputs
        .get_mut(&r.path("target/debug/tool"))
        .unwrap()
        .executed = true;
    let pass = r.pass(&t).unwrap();
    let paths: Vec<&str> = pass.inputs.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths, ["node_modules/dep/index.js", "target/debug/tool"]);
    assert!(!r.scope.is_scratch(&r.path("src/.cache/x")));
    let mut scope = r.scope.clone();
    scope.sources = source_dirs(["src/target/m.rs", "target.rs", "a.rs"].into_iter());
    assert!(!scope.is_scratch(&r.path("src/target/m.rs")));
    assert!(scope.is_scratch(&r.path("target/x")));
    assert!(r.scope.is_scratch(&r.base.join("home/.cache/pip/x")));
    assert!(!r.scope.is_scratch(&r.base.join("home/.cargo/bin/cargo")));
}

#[test]
fn keys_differ_by_all_that_is_not_a_file() {
    let r = Repo::new("key");
    let cmd = vec!["pytest".to_string(), "a b".to_string()];
    let env = BTreeMap::from([("CI".to_string(), "true".to_string())]);
    let key = Key {
        command: &cmd,
        dir: Path::new(""),
        root: Some(&r.scope.root),
        env: &env,
        scope: &r.scope,
        allow_network: false,
    };
    let base = key.digest();
    assert_eq!(base, key.digest());
    let split = vec!["pytest".to_string(), "a".to_string(), "b".to_string()];
    let env2 = BTreeMap::from([("CI".to_string(), "1".to_string())]);
    let mut scope = r.scope.clone();
    scope.ignore.push(".git".into());
    for other in [
        Key {
            command: &split,
            ..key.clone()
        },
        Key {
            dir: Path::new("web"),
            ..key.clone()
        },
        Key {
            root: None,
            ..key.clone()
        },
        Key {
            allow_network: true,
            ..key.clone()
        },
        Key {
            env: &env2,
            ..key.clone()
        },
        Key {
            scope: &scope,
            ..key.clone()
        },
    ] {
        assert_ne!(base, other.digest(), "{other:?}");
    }
}

#[test]
fn the_store_finds_any_pass_that_holds() {
    let r = Repo::new("store");
    let store = Store::new(r.base.join("store"));
    let find = |now, age| store.find("k", &mut Files::new(&r.scope), now, age);
    assert_eq!(find(100, 10), Lookup::Unknown);

    let t = r.read(&["a.txt"]);
    r.write("a.txt", "one");
    let one = Pass {
        at: 100,
        ..r.pass(&t).unwrap()
    };
    r.write("a.txt", "two");
    let two = Pass {
        at: 101,
        ..r.pass(&t).unwrap()
    };
    store.add("k", &one).unwrap();
    store.add("k", &two).unwrap();
    fs::write(r.base.join("store/k/broken.json"), "{").unwrap();

    // A revert goes back to the older pass.
    r.write("a.txt", "one");
    assert!(matches!(find(105, 10), Lookup::Holds(p, _) if p.at == 100));
    r.write("a.txt", "three");
    assert_eq!(find(105, 10), Lookup::Changed(vec!["a.txt".into()]));
    r.write("a.txt", "two");
    assert_eq!(find(200, 10), Lookup::Expired);
    // A pass from the future comes from a wrong clock.
    assert_ne!(find(100_000, 10), find(101, 10));
    store.forget("k").unwrap();
    assert_eq!(find(105, 10), Lookup::Unknown);
    store.forget("k").unwrap();

    for at in 0..40 {
        store.add("k", &Pass { at, ..one.clone() }).unwrap();
    }
    assert_eq!(fs::read_dir(r.base.join("store/k")).unwrap().count(), KEEP);
}
