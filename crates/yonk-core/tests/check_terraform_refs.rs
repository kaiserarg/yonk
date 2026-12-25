//! Bead yonk-1lp83.228: one side renames or removes a Terraform variable or
//! local value, the other adds a use of it in the same directory. The merge is
//! clean and Terraform refuses the module. Every case runs with the removal on
//! either side.

use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, is_in_dir, FileVersions, Finding, FindingKind, MergeSide,
    RepoFiles, MAX_FILE_BYTES,
};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const REGION: &str = "variable \"region\" {\n  type = string\n}\n";
const AWS_REGION: &str = "variable \"aws_region\" {\n  type = string\n}\n";
const LOCALS: &str = "locals {\n  a = 1\n}\n";
const VALUE: &str = "  value = var.region\n";

const RENAMED: &str = "{R} renamed the variable `region` to `aws_region` in variables.tf, \
    but {A} added `var.region` (line 6)";

/// The unchanged files of a repository, and how often it was asked.
#[derive(Default)]
struct Repo {
    /// Paths and texts; `None` can't be read.
    files: Vec<(&'static str, Option<String>)>,
    unlisted: bool,
    asked: Cell<usize>,
}

impl RepoFiles for Repo {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.asked.set(self.asked.get() + 1);
        let paths = self.files.iter().map(|(p, _)| p.to_string());
        (!self.unlisted).then(|| paths.filter(|p| is_in_dir(p, dir)).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.asked.set(self.asked.get() + 1);
        let text = |p: &String| self.files.iter().find(|(q, _)| q == p)?.1.clone();
        paths.iter().map(text).collect()
    }
}

fn repo(path: &'static str, text: &str) -> Repo {
    Repo {
        files: vec![(path, Some(text.to_string()))],
        ..Repo::default()
    }
}

/// One file: its path, and its base, removing and adding version.
type Case = (&'static str, [String; 3]);

fn file(path: &'static str, texts: [&str; 3]) -> Case {
    (path, texts.map(String::from))
}

fn variables() -> Case {
    file("variables.tf", [REGION, AWS_REGION, REGION])
}

fn output(body: &str) -> String {
    format!("{LOCALS}\noutput \"r\" {{\n{body}}}\n")
}

/// A `main.tf` to which the adding side adds an output with `body`.
fn main_tf(body: &str) -> Case {
    file("main.tf", [LOCALS, LOCALS, &output(body)])
}

fn in_order<T>(removing: T, adding: T, remover: MergeSide) -> (T, T) {
    match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    }
}

fn found_in(cases: &[Case], repo: Option<&Repo>, remover: MergeSide) -> Vec<Finding> {
    let merged = |[base, removing, adding]: &[String; 3]| {
        let (ours, theirs) = in_order(removing, adding, remover);
        let merge = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
        merge.text
    };
    let texts: Vec<String> = cases.iter().map(|(_, c)| merged(c)).collect();
    let files: Vec<FileVersions> = cases
        .iter()
        .zip(&texts)
        .map(|((path, [base, removing, adding]), merged)| {
            let (ours, theirs) = in_order(removing, adding, remover);
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&files, repo),
        None => check_merge(&files),
    }
}

/// Exactly one finding, in both side orders. `message` has `{R}` and `{A}` for
/// the removing and the adding side.
fn reports_in(repo: &Repo, cases: &[Case], path: &str, symbol: &str, message: &str) {
    for side in SIDES {
        let (r, a) = in_order("ours", "theirs", side);
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        assert_eq!(found_in(cases, Some(repo), side), [want], "{cases:?}");
    }
}

fn reports(cases: &[Case], path: &str, symbol: &str, message: &str) {
    reports_in(&Repo::default(), cases, path, symbol, message);
}

fn silent_in(name: &str, repo: &Repo, cases: &[Case]) {
    for side in SIDES {
        assert_eq!(found_in(cases, Some(repo), side), [], "{name}, {side:?}");
    }
}

fn silent(name: &str, cases: &[Case]) {
    silent_in(name, &Repo::default(), cases);
}

/// The bead's case is silent beside these unchanged files.
fn silent_beside(name: &str, repo: &Repo) {
    silent_in(name, repo, &[variables(), main_tf(VALUE)]);
}

/// The bead's case is silent when the merge has this file too.
fn silent_with(name: &str, other: Case) {
    silent(name, &[variables(), main_tf(VALUE), other]);
}

/// The bead's rename, with another body for the added output.
fn silent_output(body: &str) {
    silent(body, &[variables(), main_tf(body)]);
}

#[test]
fn a_renamed_variable_is_reported() {
    reports(&[variables(), main_tf(VALUE)], "main.tf", "region", RENAMED);
    reports(&[main_tf(VALUE), variables()], "main.tf", "region", RENAMED);
    let crlf = |(path, texts): Case| (path, texts.map(|t| t.replace('\n', "\r\n")));
    let cases = [crlf(variables()), crlf(main_tf(VALUE))];
    reports(&cases, "main.tf", "region", RENAMED);
}

#[test]
fn unchanged_files_without_the_name_do_not_matter() {
    let beside = Repo {
        files: vec![
            ("other.tf", Some("locals {\n  region = 1\n}\n".into())),
            ("README.md", None),
            (".hidden.tf", Some(REGION.into())),
            ("sub/variables.tf", Some(REGION.into())),
            ("sub/x.tf.json", None),
        ],
        ..Repo::default()
    };
    let cases = [variables(), main_tf(VALUE)];
    reports_in(&beside, &cases, "main.tf", "region", RENAMED);
}

#[test]
fn a_removed_variable_is_reported() {
    let message = "{R} removed the variable `region` from variables.tf, \
        but {A} added `var.region` (line 6)";
    let z = "variable \"z\" {}\n";
    let both = format!("{REGION}{z}");
    let removed = file("variables.tf", [&both, z, &both]);
    reports(&[removed, main_tf(VALUE)], "main.tf", "region", message);
    let deleted = file("variables.tf", [REGION, "", REGION]);
    reports(&[deleted, main_tf(VALUE)], "main.tf", "region", message);
    // Two new ones: it can't be told which is the new name.
    let split = format!("{AWS_REGION}{}", AWS_REGION.replace("aws", "gcp"));
    let split = file("variables.tf", [REGION, &split, REGION]);
    reports(&[split, main_tf(VALUE)], "main.tf", "region", message);
}

#[test]
fn a_renamed_local_is_reported() {
    let base = "locals {\n  x = \"a\"\n  y = 2\n}\n";
    let renamed = base.replace("x =", "z =");
    let cases = [
        file("locals.tf", [base, &renamed, base]),
        main_tf("  value = local.x\n"),
    ];
    let message = "{R} renamed the local value `x` to `z` in locals.tf, \
        but {A} added `local.x` (line 6)";
    reports(&cases, "main.tf", "x", message);
}

#[test]
fn both_edits_in_one_file_are_reported() {
    let texts = [
        format!("{REGION}\n{LOCALS}"),
        format!("{AWS_REGION}\n{LOCALS}"),
        format!("{REGION}\n{}", output(VALUE)),
    ];
    let message = "{R} renamed the variable `region` to `aws_region` in all.tf, \
        but {A} added `var.region` (line 10)";
    reports(&[("all.tf", texts)], "all.tf", "region", message);
}

#[test]
fn a_use_in_a_string_or_a_new_file_is_reported() {
    let cases = [variables(), main_tf("  value = \"x-${var.region}\"\n")];
    reports(&cases, "main.tf", "region", RENAMED);
    let cases = [variables(), file("main.tf", ["", "", &output(VALUE)])];
    reports(&cases, "main.tf", "region", RENAMED);
}

#[test]
fn a_subdirectory_is_a_module() {
    let cases = [
        file("infra/net/variables.tf", [REGION, AWS_REGION, REGION]),
        file("infra/net/main.tf", [LOCALS, LOCALS, &output(VALUE)]),
    ];
    let message = RENAMED.replace("variables.tf", "infra/net/variables.tf");
    reports(&cases, "infra/net/main.tf", "region", &message);
}

#[test]
fn an_unknown_directory_is_silent() {
    let unlisted = Repo {
        unlisted: true,
        ..Repo::default()
    };
    silent_beside("not listed", &unlisted);
    for side in SIDES {
        let cases = [variables(), main_tf(VALUE)];
        assert_eq!(found_in(&cases, None, side), [], "no repository");
    }
    let unread = Repo {
        files: vec![("other.tf", None)],
        ..Repo::default()
    };
    silent_beside("not read", &unread);
    silent_beside("not parsed", &repo("other.tf", "x {"));
    let big = format!("# {}\n", "x".repeat(MAX_FILE_BYTES));
    silent_beside("too large", &repo("other.tf", &big));
    silent_with("too large, changed", file("b.tf", ["", "", &big]));
}

#[test]
fn json_override_and_foreign_files_are_silent() {
    for path in [
        "x.tf.json",
        "override.tf",
        "x_override.tf",
        "x.tofu",
        "x.tofu.json",
        "terragrunt.hcl",
    ] {
        silent_beside(path, &repo(path, ""));
        silent_with(path, file(path, ["", "", "{}\n"]));
    }
}

#[test]
fn text_is_silent() {
    for body in [
        "  # var.region\n  value = 1\n",
        "  // var.region\n  value = 1\n",
        "  /* var.region */\n  value = 1\n",
        "  value = \"var.region\"\n",
        "  value = \"$${var.region}\"\n",
        "  value = <<EOT\nvar.region\nEOT\n",
        "  value = <<-EOT\n  ${var.region} $${var.region}\n  EOT\n",
    ] {
        silent_output(body);
    }
}

#[test]
fn other_names_are_silent() {
    for body in [
        "  value = module.var.region\n",
        "  value = local.region\n",
        "  value = var.region-a\n",
        "  value = [for var in local.xs : var.region]\n",
        "  dynamic \"var\" {\n    for_each = []\n    content {\n      a = var.region\n    }\n  }\n",
    ] {
        silent_output(body);
    }
    // `local.x` is a configuration of the provider `local` here.
    let base = "locals {\n  x = 1\n}\n";
    let removed = file("locals.tf", [base, "", base]);
    silent("provider", &[removed, main_tf("  provider = local.x\n")]);
}

#[test]
fn a_name_that_is_still_declared_is_silent() {
    silent_beside("unchanged file", &repo("other.tf", REGION));
    silent_with("moved", file("other.tf", ["", REGION, ""]));
}

#[test]
fn a_change_of_one_side_is_silent() {
    let both = output(VALUE);
    // The removing side did both.
    let same = file("variables.tf", [REGION, AWS_REGION, REGION]);
    let main = file("main.tf", [LOCALS, &both, LOCALS]);
    silent("one side", &[same, main]);
    // The use was there before.
    let old = file("main.tf", [&both, &both, &format!("{both}\n# x\n")]);
    silent("broken by the remover", &[variables(), old]);
    // An unchanged file has a use: the remover's own version was broken.
    silent_beside("still used", &repo("other.tf", &both));
    // Never declared.
    let other = file("variables.tf", [LOCALS, "", LOCALS]);
    silent("never declared", &[other, main_tf(VALUE)]);
    // Both sides removed it.
    let gone = file("variables.tf", [REGION, "", ""]);
    silent("both removed", &[gone, main_tf(VALUE)]);
}

#[test]
fn another_directory_is_silent() {
    let use_elsewhere = file("b/main.tf", [LOCALS, LOCALS, &output(VALUE)]);
    silent("elsewhere", &[variables(), use_elsewhere]);
}

#[test]
fn the_repository_is_asked_only_for_a_finding() {
    let added = "variable \"new\" {}\n";
    let cases = [
        // Nothing lost.
        [
            file("variables.tf", [REGION, &format!("{REGION}{added}"), REGION]),
            main_tf(VALUE),
        ],
        // No use added.
        [variables(), main_tf("  value = 1\n")],
        [variables(), main_tf("  value = local.a\n")],
    ];
    for case in &cases {
        let repo = Repo::default();
        silent_in("cost", &repo, case);
        assert_eq!(repo.asked.get(), 0, "{case:?}");
    }
    let repo = Repo::default();
    found_in(&[variables(), main_tf(VALUE)], Some(&repo), MergeSide::Ours);
    assert_eq!(repo.asked.get(), 1);
}
