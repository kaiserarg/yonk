//! `bun.lock` merges (`structured/bun_lock.rs`). The fixtures and their
//! sources are in `fixtures/bun_lock/`.

use yonk_core::structured::{self, Format, Structured};

const ELYSIA: &str = include_str!("fixtures/bun_lock/elysia.bun.lock");
const BUN: &str = include_str!("fixtures/bun_lock/oven-sh-bun.bun.lock");
const BASE: &str = include_str!("fixtures/bun_lock/generated-base.bun.lock");
const OURS: &str = include_str!("fixtures/bun_lock/generated-ours.bun.lock");
const THEIRS: &str = include_str!("fixtures/bun_lock/generated-theirs.bun.lock");
const BOTH: &str = include_str!("fixtures/bun_lock/generated-both.bun.lock");

fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    structured::merge(Format::BunLock, base, ours, theirs)
}

/// The same result whichever side is ours.
fn either_way(base: &str, ours: &str, theirs: &str) -> Structured {
    let one = merge(base, ours, theirs);
    let other = merge(base, theirs, ours);
    assert_eq!(one.is_conflict(), other.is_conflict(), "{one:?} {other:?}");
    if !one.is_conflict() {
        assert_eq!(one, other);
    }
    one
}

fn clash(base: &str, ours: &str, theirs: &str) -> String {
    let got = either_way(base, ours, theirs);
    got.clash_key()
        .unwrap_or_else(|| panic!("no conflict: {got:?}"))
        .to_owned()
}

/// A lockfile as Bun lays it out: `(path, version, deps)` per workspace and
/// `(key, resolution, deps)` per package.
type Deps<'a> = &'a [(&'a str, &'a str)];
fn lock(workspaces: &[(&str, &str, Deps)], packages: &[(&str, &str, Deps)]) -> String {
    let mut s = "{\n  \"lockfileVersion\": 1,\n  \"workspaces\": {\n".to_owned();
    for (path, version, deps) in workspaces {
        let name = path.rsplit('/').next().unwrap();
        let name = if name.is_empty() { "root" } else { name };
        s += &format!("    \"{path}\": {{\n      \"name\": \"{name}\",\n");
        if !version.is_empty() {
            s += &format!("      \"version\": \"{version}\",\n");
        }
        if !deps.is_empty() {
            s += "      \"dependencies\": {\n";
            for (n, v) in *deps {
                s += &format!("        \"{n}\": \"{v}\",\n");
            }
            s += "      },\n";
        }
        s += "    },\n";
    }
    s += "  },\n  \"packages\": {\n";
    let entries: Vec<String> = packages
        .iter()
        .map(|(key, resolution, deps)| {
            let deps: Vec<String> = deps
                .iter()
                .map(|(n, v)| format!("\"{n}\": \"{v}\""))
                .collect();
            let info = match deps.is_empty() {
                true => "{}".to_owned(),
                false => format!("{{ \"dependencies\": {{ {} }} }}", deps.join(", ")),
            };
            format!("    \"{key}\": [\"{resolution}\", \"\", {info}, \"sha512-x\"],\n")
        })
        .collect();
    s + &entries.join("\n") + "  }\n}\n"
}

/// One root workspace.
fn root(deps: Deps, packages: &[(&str, &str, Deps)]) -> String {
    lock(&[("", "", deps)], packages)
}

#[test]
fn both_add_gives_the_bytes_bun_writes() {
    assert_eq!(either_way(BASE, OURS, THEIRS), Structured::Clean(BOTH.to_owned()));
}

#[test]
fn real_lockfiles_keep_every_byte_the_two_sides_did_not_change() {
    for (real, first, second) in [
        (ELYSIA, "\"@ark/schema\": [", "\"@ark/util\": ["),
        (BUN, "\"@esbuild/aix-ppc64\": [", "\"@esbuild/android-arm\": ["),
    ] {
        // Each side changes the integrity of one entry.
        let edit = |key: &str| -> String {
            real.split_inclusive('\n')
                .map(|l| match l.trim_start().starts_with(key) {
                    true => l.replace("sha512-", "sha512-new"),
                    false => l.to_owned(),
                })
                .collect()
        };
        let (ours, theirs) = (edit(first), edit(second));
        assert!(ours != real && theirs != real);
        let want: String = ours
            .split_inclusive('\n')
            .zip(theirs.split_inclusive('\n'))
            .zip(real.split_inclusive('\n'))
            .map(|((o, t), b)| if o == b { t } else { o })
            .collect();
        assert_eq!(either_way(real, &ours, &theirs), Structured::Clean(want));
    }
}

#[test]
fn a_comma_before_the_end_of_an_inline_array_is_bun_own_layout() {
    // As in sst/opencode's `@yuuang/ffi-rs-win32-ia32-msvc`.
    let base = root(&[("a", "1")], &[("a", "a@1.0.0", &[])])
        .replace("{}", "{ \"cpu\": [ \"x64\", \"ia32\", ] }");
    let ours = base.replace("sha512-x", "sha512-y");
    let theirs = base.replace("\"a\": \"1\"", "\"a\": \"^1\"");
    let want = theirs.replace("sha512-x", "sha512-y");
    assert_eq!(either_way(&base, &ours, &theirs), Structured::Clean(want));
}

#[test]
fn a_real_lockfile_takes_a_removal_and_an_addition() {
    // ours drops a root devDependency and its entry; theirs adds one.
    let drop_line = |text: &str, start: &str| -> String {
        let line = text.lines().find(|l| l.trim_start().starts_with(start)).unwrap();
        let entry = format!("{line}\n");
        match line.ends_with("],") {
            true => text.replace(&format!("{entry}\n"), ""),
            false => text.replace(&entry, ""),
        }
    };
    let ours = drop_line(&drop_line(BUN, "\"prettier\": \""), "\"prettier\": [");
    let theirs = BUN
        .replace("        \"esbuild\":", "        \"aaa\": \"1.0.0\",\n        \"esbuild\":")
        .replace(
            "  \"packages\": {\n",
            "  \"packages\": {\n    \"aaa\": [\"aaa@1.0.0\", \"\", {}, \"sha512-x\"],\n\n",
        );
    let want = drop_line(&drop_line(&theirs, "\"prettier\": \""), "\"prettier\": [");
    assert_eq!(either_way(BUN, &ours, &theirs), Structured::Clean(want));
}

#[test]
fn one_side_adds_and_the_other_removes() {
    let base = root(&[("b", "1.0.0")], &[("b", "b@1.0.0", &[])]);
    let ours = root(
        &[("a", "1.0.0"), ("b", "1.0.0")],
        &[("a", "a@1.0.0", &[]), ("b", "b@1.0.0", &[])],
    );
    let theirs = root(
        &[("b", "1.0.0"), ("c", "1.0.0")],
        &[("b", "b@1.0.0", &[]), ("c", "c@1.0.0", &[])],
    );
    let gone = root(&[("c", "1.0.0")], &[("c", "c@1.0.0", &[])]);
    let want = root(
        &[("a", "1.0.0"), ("c", "1.0.0")],
        &[("a", "a@1.0.0", &[]), ("c", "c@1.0.0", &[])],
    );
    assert_eq!(either_way(&base, &ours, &gone), Structured::Clean(want));
    let all = root(
        &[("a", "1.0.0"), ("b", "1.0.0"), ("c", "1.0.0")],
        &[("a", "a@1.0.0", &[]), ("b", "b@1.0.0", &[]), ("c", "c@1.0.0", &[])],
    );
    assert_eq!(either_way(&base, &ours, &theirs), Structured::Clean(all));
}

#[test]
fn both_bump_one_package() {
    let at = |v: &str| root(&[("a", v)], &[("a", &format!("a@{v}"), &[])]);
    assert_eq!(clash(&at("1.0.0"), &at("1.1.0"), &at("1.2.0")), "workspaces..dependencies.a");
    // The same bump is one change.
    assert_eq!(
        either_way(&at("1.0.0"), &at("1.1.0"), &at("1.1.0")),
        Structured::Clean(at("1.1.0"))
    );
    // The entry alone, under an unchanged range, conflicts too.
    let locked = |v: &str| root(&[("a", "^1.0.0")], &[("a", &format!("a@{v}"), &[])]);
    assert_eq!(clash(&locked("1.0.0"), &locked("1.1.0"), &locked("1.2.0")), "packages.a");
}

#[test]
fn the_projects_own_version_takes_the_higher_one() {
    let at = |v: &str| lock(&[("", v, &[("a", "1")])], &[("a", "a@1.0.0", &[])]);
    assert_eq!(
        either_way(&at("1.0.0"), &at("1.1.0"), &at("1.2.0")),
        Structured::Clean(at("1.2.0"))
    );
    assert_eq!(clash(&at("2.0.0"), &at("1.1.0"), &at("1.2.0")), "workspaces..version");
    // Another workspace's version has no such rule, as in package-lock.json.
    let other = |v: &str| {
        lock(
            &[("", "", &[]), ("p/x", v, &[])],
            &[("x", "x@workspace:p/x", &[])],
        )
    };
    assert_eq!(
        clash(&other("1.0.0"), &other("1.1.0"), &other("1.2.0")),
        "workspaces.p/x.version"
    );
}

#[test]
fn two_workspace_packages() {
    let ws = |x: Deps, y: Deps, more: &[(&str, &str, Deps)]| {
        let mut packages: Vec<(&str, &str, Deps)> = more.to_vec();
        packages.push(("x", "x@workspace:p/x", &[]));
        packages.push(("y", "y@workspace:p/y", &[]));
        lock(&[("", "", &[]), ("p/x", "", x), ("p/y", "", y)], &packages)
    };
    let a: (&str, &str, Deps) = ("a", "a@1.0.0", &[]);
    let b: (&str, &str, Deps) = ("b", "b@1.0.0", &[]);
    let base = ws(&[], &[], &[]);
    let ours = ws(&[("a", "1")], &[], &[a]);
    let theirs = ws(&[], &[("b", "1")], &[b]);
    let want = ws(&[("a", "1")], &[("b", "1")], &[a, b]);
    assert_eq!(either_way(&base, &ours, &theirs), Structured::Clean(want));
}

#[test]
fn a_removed_package_still_named_conflicts() {
    let a: (&str, &str, Deps) = ("a", "a@1.0.0", &[]);
    let needs_a: (&str, &str, Deps) = ("b", "b@1.0.0", &[("a", "^1")]);
    let base = root(&[("a", "1")], &[a]);
    let ours = root(&[("c", "1")], &[("c", "c@1.0.0", &[])]);
    let theirs = root(&[("a", "1"), ("b", "1")], &[a, needs_a]);
    assert_eq!(clash(&base, &ours, &theirs), "packages.a");
}

#[test]
fn a_dependency_that_would_resolve_elsewhere_conflicts() {
    // ours moves the hoisted `x` to 2 and nests 1 under `m`; theirs adds `q`,
    // which needs 1 and would now get 2.
    let m: (&str, &str, Deps) = ("m", "m@1.0.0", &[("x", "^1")]);
    let q: (&str, &str, Deps) = ("q", "q@1.0.0", &[("x", "^1")]);
    let x1: (&str, &str, Deps) = ("x", "x@1.0.0", &[]);
    let base = root(&[("m", "1")], &[m, x1]);
    let ours = root(
        &[("m", "1"), ("x", "2")],
        &[m, ("x", "x@2.0.0", &[]), ("m/x", "x@1.0.0", &[])],
    );
    let theirs = root(&[("m", "1"), ("q", "1")], &[m, q, x1]);
    assert_eq!(clash(&base, &ours, &theirs), "packages.x");
}

#[test]
fn a_package_nothing_needs_any_more_conflicts() {
    let a: (&str, &str, Deps) = ("a", "a@1.0.0", &[("c", "1")]);
    let b: (&str, &str, Deps) = ("b", "b@1.0.0", &[("c", "1")]);
    let c: (&str, &str, Deps) = ("c", "c@1.0.0", &[]);
    let d: (&str, &str, Deps) = ("d", "d@1.0.0", &[]);
    let base = root(&[("a", "1"), ("b", "1"), ("d", "1")], &[a, b, c, d]);
    let ours = root(&[("b", "1"), ("d", "1")], &[b, c, d]);
    let theirs = root(&[("a", "1"), ("d", "1")], &[a, c, d]);
    assert_eq!(clash(&base, &ours, &theirs), "packages.c");
}

#[test]
fn a_catalog_entry_or_patched_version_that_is_gone_conflicts() {
    let with = |top: &str, deps: Deps| {
        root(deps, &[("a", "a@1.0.0", &[])]).replace("  \"packages\"", &format!("{top}  \"packages\""))
    };
    let catalog = "  \"catalog\": {\n    \"a\": \"1\",\n    \"z\": \"1\",\n  },\n";
    let less = "  \"catalog\": {\n    \"z\": \"1\",\n  },\n";
    let base = with(catalog, &[("a", "1")]);
    let ours = with(less, &[("a", "1")]);
    let theirs = with(catalog, &[("a", "catalog:")]);
    assert_eq!(clash(&base, &ours, &theirs), "catalog.a");

    let patch = "  \"patchedDependencies\": {\n    \"a@1.0.0\": \"p/a.patch\",\n  },\n";
    let base = with("", &[("a", "^1")]);
    let ours = base.replace("a@1.0.0", "a@1.0.1");
    let theirs = with(patch, &[("a", "^1")]);
    assert_eq!(clash(&base, &ours, &theirs), "patchedDependencies.a@1.0.0");
}

#[test]
fn a_changed_override_or_catalog_entry_holds_the_other_sides_dependencies() {
    // ours changes what `z` must be; theirs adds a dependency that was
    // resolved without that: `q` keeps a nested `z@2` of its own.
    let z: (&str, &str, Deps) = ("z", "z@1.0.0", &[]);
    let q: (&str, &str, Deps) = ("q", "q@1.0.0", &[("z", "^2")]);
    let nested: (&str, &str, Deps) = ("q/z", "z@2.0.0", &[]);
    for (top, name) in [("overrides", "z"), ("catalog", "z")] {
        let with = |value: &str, deps: Deps, packages: &[(&str, &str, Deps)]| {
            let map = match value.is_empty() {
                true => String::new(),
                false => format!("  \"{top}\": {{\n    \"{name}\": \"{value}\",\n  }},\n"),
            };
            root(deps, packages).replace("  \"packages\"", &format!("{map}  \"packages\""))
        };
        let spec = if top == "catalog" { "catalog:" } else { "^1" };
        let base = with("^1", &[("z", spec)], &[z]);
        let ours = with("1.0.0", &[("z", spec)], &[z]);
        let added: Deps = &[("q", "1"), ("z", spec)];
        let theirs = match top {
            "catalog" => {
                // A second workspace that takes the catalog's old range.
                let a: (&str, &str, Deps) = ("a", "a@workspace:p/a", &[]);
                lock(&[("", "", &[("z", spec)]), ("p/a", "", &[("z", spec)])], &[a, z])
                    .replace(
                        "  \"packages\"",
                        "  \"catalog\": {\n    \"z\": \"^1\",\n  },\n  \"packages\"",
                    )
            }
            _ => with("^1", added, &[q, z, nested]),
        };
        assert_eq!(clash(&base, &ours, &theirs), format!("{top}.z"));
    }
}

#[test]
fn lockfile_versions() {
    let a = root(&[("a", "1")], &[("a", "a@1.0.0", &[])]);
    let b = a.replace("sha512-x", "sha512-y");
    let c = a.replace("\"a\": \"1\"", "\"a\": \"^1\"");
    let v = |text: &str, n: u32| text.replace("\"lockfileVersion\": 1", &format!("\"lockfileVersion\": {n}"));
    assert_eq!(clash(&a, &v(&b, 2), &c), "lockfileVersion");
    // Unknown to Yonk: git's line merge.
    assert_eq!(
        either_way(&v(&a, 99), &v(&b, 99), &v(&c, 99)),
        Structured::Unsupported
    );
    // Versions 0 and 2 are read.
    for n in [0, 2] {
        assert!(matches!(
            either_way(&v(&a, n), &v(&b, n), &v(&c, n)),
            Structured::Clean(_)
        ));
    }
}

#[test]
fn a_version_that_does_not_parse_conflicts() {
    let base = root(&[("a", "1")], &[("a", "a@1.0.0", &[])]);
    let ours = base.replace("sha512-x", "sha512-y");
    for bad in ["a@one", "a@1.0", "a", "a@"] {
        let theirs = base
            .replace("\"a\": \"1\"", "\"a\": \"^1\"")
            .replace("a@1.0.0", bad);
        assert_eq!(clash(&base, &ours, &theirs), "packages.a", "{bad}");
    }
    for good in ["a@1.0.0-rc.1+b.2", "a@github:o/r#abc", "@s/a@git+ssh://git@h/r.git#abc"] {
        let theirs = base
            .replace("\"a\": \"1\"", "\"a\": \"^1\"")
            .replace("a@1.0.0", good);
        assert!(matches!(either_way(&base, &ours, &theirs), Structured::Conflict(_) | Structured::Clean(_)));
        assert!(!merge(&base, &base.replace("\"a\": \"1\"", "\"a\": \"^1\""), &theirs).is_conflict(), "{good}");
    }
}

#[test]
fn a_layout_bun_does_not_write_is_left_to_lines() {
    let base = root(&[("a", "1")], &[("a", "a@1.0.0", &[])]);
    let ours = base.replace("sha512-x", "sha512-y");
    let theirs = base.replace("\"a\": \"1\"", "\"a\": \"^1\"");
    for (name, odd) in [
        ("crlf", theirs.replace('\n', "\r\n")),
        ("comment", theirs.replace("{\n  \"l", "{\n  // c\n  \"l")),
        ("duplicate key", theirs.replace("\"a\": \"^1\",\n", "\"a\": \"^1\",\n        \"a\": \"^1\",\n")),
        ("no blank", theirs.replace("\n\n", "\n") + " "),
        ("not json", "nonsense\n".to_owned()),
        ("empty", String::new()),
    ] {
        assert_eq!(either_way(&base, &ours, &odd), Structured::Unsupported, "{name}");
    }
}

#[test]
fn yonk_routes_the_file_by_name() {
    assert_eq!(
        structured::format_for(std::path::Path::new("web/bun.lock")),
        Some(Format::BunLock)
    );
    assert!(structured::ATTR_PATTERNS.contains(&"bun.lock"));
}
