//! A `uv.lock` project block where one side adds a dependency and the other
//! changes another's version range. The base's `requires-dist` holds `birch`
//! twice, `specifier` before `marker` as uv writes it: out of byte order, so
//! the shared array sub-merge refuses the block.

use yonk_core::structured::toml_lock::Flavor;
use yonk_core::structured::{merge, Format, Structured};

#[derive(Clone)]
struct Lock {
    python: &'static str,
    /// Name and version of each package besides the project.
    packages: Vec<(&'static str, &'static str)>,
    dependencies: Vec<&'static str>,
    dev: Vec<&'static str>,
    /// The items of `requires-dist`, without their indent.
    dist: Vec<&'static str>,
    requires_dev: Vec<&'static str>,
}

const CEDAR: &str = r#"{ name = "cedar", specifier = ">=2,<3" }"#;
const CEDAR_4: &str = r#"{ name = "cedar", specifier = ">=2,<4" }"#;
const CEDAR_5: &str = r#"{ name = "cedar", specifier = ">=2,<5" }"#;
const DUNE: &str = r#"{ name = "dune", specifier = ">=1" }"#;

fn base() -> Lock {
    Lock {
        python: ">=3.10",
        packages: vec![
            ("amber", "1.0.0"),
            ("birch", "1.0.0"),
            ("cedar", "2.0.0"),
            ("dune", "1.0.0"),
            ("elm", "1.0.0"),
            ("flint", "1.0.0"),
        ],
        dependencies: vec!["amber", "birch", "cedar"],
        dev: vec!["elm", "flint"],
        dist: vec![
            r#"{ name = "amber", specifier = ">=1" }"#,
            r#"{ name = "birch", specifier = ">=1" }"#,
            r#"{ name = "birch", marker = "extra == 'fast'", specifier = ">=1" }"#,
            CEDAR,
        ],
        requires_dev: vec![
            r#"{ name = "elm", specifier = "==1.0.0" }"#,
            r#"{ name = "flint", specifier = "==1.0.0" }"#,
        ],
    }
}

/// The base with one change.
fn with(change: impl FnOnce(&mut Lock)) -> Lock {
    let mut lock = base();
    change(&mut lock);
    lock
}

fn swap(items: &mut [&'static str], from: &str, to: &'static str) {
    *items.iter_mut().find(|i| **i == from).unwrap() = to;
}

fn array(head: &str, items: impl IntoIterator<Item = String>) -> String {
    let items: String = items.into_iter().map(|i| format!("    {i},\n")).collect();
    format!("{head} = [\n{items}]\n")
}

impl Lock {
    fn text(&self) -> String {
        let names = |v: &[&str]| -> Vec<String> {
            v.iter().map(|n| format!("{{ name = \"{n}\" }}")).collect()
        };
        let items = |v: &[&str]| -> Vec<String> { v.iter().map(|i| i.to_string()).collect() };
        let mut blocks: Vec<String> = self
            .packages
            .iter()
            .map(|(n, v)| {
                format!(
                    "[[package]]\nname = \"{n}\"\nversion = \"{v}\"\nsource = {{ registry = \"https://pypi.org/simple\" }}\nsdist = {{ url = \"https://files.example/{n}-{v}.tar.gz\", hash = \"sha256:{n}{v}\" }}\n"
                )
            })
            .collect();
        blocks.push(format!(
            "[[package]]\nname = \"zephyr\"\nversion = \"0.1.0\"\nsource = {{ editable = \".\" }}\n{}\n[package.dev-dependencies]\n{}\n[package.metadata]\n{}provides-extras = [\"fast\"]\n\n[package.metadata.requires-dev]\n{}",
            array("dependencies", names(&self.dependencies)),
            array("dev", names(&self.dev)),
            array("requires-dist", items(&self.dist)),
            array("dev", items(&self.requires_dev)),
        ));
        format!(
            "version = 1\nrevision = 3\nrequires-python = \"{}\"\n\n{}",
            self.python,
            blocks.join("\n")
        )
    }
}

fn run(base: &str, ours: &str, theirs: &str) -> Structured {
    merge(Format::TomlLock(Flavor::Uv), base, ours, theirs)
}

#[track_caller]
fn clean(ours: &Lock, theirs: &Lock, want: &Lock) {
    let (b, o, t, want) = (base().text(), ours.text(), theirs.text(), want.text());
    assert_eq!(run(&b, &o, &t), Structured::Clean(want.clone()));
    assert_eq!(run(&b, &t, &o), Structured::Clean(want), "swapped");
}

#[track_caller]
fn conflict_text(b: &str, o: &str, t: &str) {
    for (o, t) in [(o, t), (t, o)] {
        let got = run(b, o, t);
        assert_eq!(got.clash_key(), Some("package.zephyr"), "{got:?}");
    }
}

#[track_caller]
fn conflict(base: &Lock, ours: &Lock, theirs: &Lock) {
    conflict_text(&base.text(), &ours.text(), &theirs.text());
}

fn range(lock: &mut Lock) {
    swap(&mut lock.dist, CEDAR, CEDAR_4);
}

/// `dune` is already locked for another package, as in litellm.
fn add_dev(lock: &mut Lock) {
    lock.dev.insert(0, "dune");
    lock.requires_dev
        .insert(0, r#"{ name = "dune", specifier = "==1.0.0" }"#);
}

fn add_dependency(lock: &mut Lock) {
    lock.dependencies.push("dune");
    lock.dist.push(DUNE);
}

#[test]
fn dev_dependency_and_range() {
    let want = with(|l| {
        add_dev(l);
        range(l);
    });
    clean(&with(add_dev), &with(range), &want);
}

#[test]
fn dependency_and_range() {
    let want = with(|l| {
        add_dependency(l);
        range(l);
    });
    clean(&with(add_dependency), &with(range), &want);
}

/// The added dependency brings its own package block.
#[test]
fn dependency_with_new_package_and_range() {
    let add = |l: &mut Lock| {
        l.packages.push(("gale", "1.0.0"));
        l.dependencies.push("gale");
        l.dist.push(r#"{ name = "gale", specifier = ">=1" }"#);
    };
    let want = with(|l| {
        add(l);
        range(l);
    });
    clean(&with(add), &with(range), &want);
}

#[test]
fn both_change_one_range() {
    let other = with(|l| swap(&mut l.dist, CEDAR, CEDAR_5));
    conflict(&base(), &with(range), &other);
    // Also next to an addition that would merge.
    let more = with(|l| {
        add_dependency(l);
        swap(&mut l.dist, CEDAR, CEDAR_5);
    });
    conflict(&base(), &with(range), &more);
}

/// One side drops `dune`'s block; the other's new dependency needs it.
#[test]
fn removed_package_needed_by_new_dependency() {
    let dropped = with(|l| {
        l.packages.retain(|p| p.0 != "dune");
        range(l);
    });
    conflict(&base(), &with(add_dependency), &dropped);
    conflict(&base(), &with(add_dev), &dropped);
}

/// `gale` has no block in any version.
#[test]
fn dependency_without_a_block() {
    let everywhere = with(|l| {
        l.dependencies.push("gale");
        l.dist.push(r#"{ name = "gale", specifier = ">=1" }"#);
    });
    conflict(&base(), &everywhere, &with(range));
    let dependency_only = with(|l| l.dependencies.push("gale"));
    conflict(&base(), &dependency_only, &with(range));
    let metadata_only = with(|l| l.dist.push(r#"{ name = "gale", specifier = ">=1" }"#));
    conflict(&base(), &metadata_only, &with(range));
}

/// The new range was never resolved against the other side's version.
#[test]
fn range_against_a_relocked_version() {
    let relocked = with(|l| {
        l.packages[2] = ("cedar", "2.5.0");
        add_dependency(l);
    });
    conflict(&base(), &with(range), &relocked);
    // A package that neither side's requirements changed can be re-locked.
    let elsewhere = |l: &mut Lock| {
        l.packages[0] = ("amber", "1.1.0");
        add_dependency(l);
    };
    let want = with(|l| {
        elsewhere(l);
        range(l);
    });
    clean(&with(elsewhere), &with(range), &want);
}

#[test]
fn removed_requirement_and_range() {
    let removed = with(|l| {
        l.dependencies.retain(|d| *d != "cedar");
        l.dist.retain(|i| *i != CEDAR);
    });
    conflict(&base(), &removed, &with(range));
}

#[test]
fn different_python_ranges() {
    // Only one side changed it, so the preamble itself would merge.
    let python = with(|l| {
        l.python = ">=3.11";
        add_dependency(l);
    });
    conflict(&base(), &python, &with(range));
}

#[test]
fn unusual_requires_dist() {
    let (b, o, t) = (
        base().text(),
        with(add_dependency).text(),
        with(range).text(),
    );
    let sub = |text: &str, from: &str, to: &str| {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text.replace(from, to)
    };
    // Two items on one line.
    let joined = sub(&o, &format!("{CEDAR},\n    {DUNE}"), &format!("{CEDAR}, {DUNE}"));
    conflict_text(&b, &joined, &t);
    // Names out of order.
    let unsorted = sub(
        &o,
        &format!("{CEDAR},\n    {DUNE}"),
        &format!("{DUNE},\n    {CEDAR}"),
    );
    conflict_text(&b, &unsorted, &t);
    // An array of one item, on one line.
    let items = array("requires-dist", base().dist.iter().map(|i| i.to_string()));
    let single = sub(&b, &items, &format!("requires-dist = [{DUNE}]\n"));
    conflict_text(&b, &single, &t);
}
