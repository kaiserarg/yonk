//! Bead yonk-1lp83.382: one side renames or removes a Terraform resource or an
//! output of a local module, the other adds a use of it. The merge is clean and
//! Terraform refuses it. Every case runs with the removal on either side.

use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, is_in_dir, FileVersions, Finding, FindingKind, MergeSide,
    RepoFiles, MAX_FILE_BYTES,
};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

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

const ID: &str = "output \"id\" {\n  value = 1\n}\n";
const IDENT: &str = "output \"ident\" {\n  value = 1\n}\n";
const CALL: &str = "module \"n\" {\n  source = \"./n\"\n}\n";
const USE_ID: &str = "  value = module.n.id\n";
const RENAMED_ID: &str = "{R} renamed the output `id` to `ident` in n/main.tf, \
    but {A} added `module.n.id` (line 6)";

const WEB: &str = "resource \"null_resource\" \"web\" {\n}\n";
const SITE: &str = "resource \"null_resource\" \"site\" {\n}\n";
const USE_WEB: &str = "  value = null_resource.web.id\n";
const REMOVED_WEB: &str = "{R} removed the resource `web` from r.tf, \
    but {A} added `null_resource.web` (line 4)";

fn output(before: &str, body: &str) -> String {
    format!("{before}\noutput \"o\" {{\n{body}}}\n")
}

/// The other side adds an output with `body` to the file `path`.
fn adds_output(path: &'static str, before: &str, body: &str) -> Case {
    file(path, [before, before, &output(before, body)])
}

/// The bead's rename of an output.
fn child() -> Case {
    file("n/main.tf", [ID, IDENT, ID])
}

/// The bead's rename of a resource.
fn resource() -> Case {
    file("r.tf", [WEB, SITE, WEB])
}

fn output_case() -> Vec<Case> {
    vec![child(), adds_output("main.tf", CALL, USE_ID)]
}

fn resource_case() -> Vec<Case> {
    vec![resource(), adds_output("main.tf", "# m\n", USE_WEB)]
}

/// The case `base` is silent when the merge has the file `other` too.
fn silent_with(base: &[Case], other: Case) {
    let name = format!("with {other:?}");
    silent(&name, &[base, &[other]].concat());
}

#[test]
fn a_renamed_output_is_reported() {
    reports(&output_case(), "main.tf", "id", RENAMED_ID);
}

#[test]
fn a_renamed_resource_is_reported() {
    reports(&resource_case(), "main.tf", "web", REMOVED_WEB);
    // With a body, the new name is known.
    let body = "{\n  triggers = {}\n}\n";
    let [web, site] = [WEB, SITE].map(|t| t.replace("{\n}\n", body));
    let renamed = "{R} renamed the resource `web` to `site` in r.tf, \
        but {A} added `null_resource.web` (line 4)";
    let main = adds_output("main.tf", "# m\n", USE_WEB);
    let cases = [file("r.tf", [&web, &site, &web]), main.clone()];
    reports(&cases, "main.tf", "web", renamed);
    // A `moved` block doesn't keep the old name.
    let moved = "moved {\n  from = null_resource.web\n  to   = null_resource.site\n}\n";
    let cases = [file("r.tf", [&web, &format!("{site}{moved}"), &web]), main];
    reports(&cases, "main.tf", "web", renamed);
}

#[test]
fn an_index_of_a_counted_resource_is_reported() {
    let web = WEB.replace("{\n", "{\n  count = 1\n");
    let site = web.replace("web", "site");
    let message = "{R} renamed the resource `web` to `site` in r.tf, \
        but {A} added `null_resource.web` (line 4)";
    let cases = [
        file("r.tf", [&web, &site, &web]),
        adds_output("main.tf", "# m\n", "  value = null_resource.web[0].id\n"),
    ];
    reports(&cases, "main.tf", "web", message);
    // Without the index it was broken before the merge.
    let main = adds_output("main.tf", "# m\n", USE_WEB);
    silent("no index", &[file("r.tf", [&web, &site, &web]), main]);
}

#[test]
fn a_call_in_another_file_is_reported() {
    let cases = [child(), adds_output("out.tf", "# m\n", USE_ID)];
    let message = RENAMED_ID.replace("line 6", "line 4");
    reports_in(&repo("main.tf", CALL), &cases, "out.tf", "id", &message);
    // In another directory, with a comment after the path.
    let call = CALL.replace("\"./n\"", "\"../n/\" # the module");
    let cases = [child(), adds_output("app/main.tf", &call, USE_ID)];
    reports(&cases, "app/main.tf", "id", RENAMED_ID);
}

#[test]
fn a_new_call_with_its_use_is_reported() {
    let main = file("main.tf", ["", "", &output(CALL, USE_ID)]);
    reports(&[child(), main], "main.tf", "id", RENAMED_ID);
}

#[test]
fn an_output_that_is_gone_is_reported() {
    let message = "{R} removed the output `id` from n/main.tf, \
        but {A} added `module.n.id` (line 6)";
    let main = || adds_output("main.tf", CALL, USE_ID);
    // The whole directory.
    let deleted = file("n/main.tf", [ID, "", ID]);
    reports(&[deleted, main()], "main.tf", "id", message);
    let other = "output \"z\" {\n  value = 2\n}\n";
    let both = format!("{ID}{other}");
    let removed = file("n/main.tf", [&both, other, &both]);
    reports(&[removed, main()], "main.tf", "id", message);
}

#[test]
fn a_source_that_is_no_relative_path_is_silent() {
    for source in [
        "\"n\"",
        "\"/n\"",
        "\"hashicorp/n/aws\"",
        "\"git::https://example.com/n.git\"",
        "\"github.com/a/n\"",
        "\"./${var.x}n\"",
        "\"./n//m\"",
        "\"./m\"",
        "\"../n\"",
    ] {
        let call = CALL.replace("\"./n\"", source);
        let cases = [child(), adds_output("main.tf", &call, USE_ID)];
        silent(source, &cases);
    }
}

#[test]
fn a_data_source_is_silent() {
    for body in [
        "  value = data.null_resource.web.id\n",
        "  value = data.null_resource.web\n",
        "  value = module.null_resource.web.id\n",
    ] {
        silent(body, &[resource(), adds_output("main.tf", "# m\n", body)]);
    }
}

#[test]
fn a_bound_name_is_silent() {
    for body in [
        "  value = [for null_resource in [] : null_resource.web]\n",
        "  value = { for k, null_resource in {} : k => null_resource.web }\n",
        "  value = \"%{ for null_resource in [] }${null_resource.web}%{ endfor }\"\n",
        "  dynamic \"null_resource\" {\n    for_each = []\n    content {\n      a = null_resource.web\n    }\n  }\n",
        "  dynamic \"x\" {\n    for_each = []\n    iterator = null_resource\n    content {\n      a = null_resource.web\n    }\n  }\n",
    ] {
        silent(body, &[resource(), adds_output("main.tf", "# m\n", body)]);
    }
    let body = "  value = [for module in [] : module.n.id]\n";
    silent(body, &[child(), adds_output("main.tf", CALL, body)]);
}

#[test]
fn the_new_name_of_a_moved_resource_is_silent() {
    let moved = "moved {\n  from = null_resource.web\n  to   = null_resource.site\n}\n";
    let renamed = file("r.tf", [WEB, &format!("{SITE}{moved}"), WEB]);
    let body = "  value = null_resource.site.id\n";
    silent(
        "new name",
        &[renamed, adds_output("main.tf", "# m\n", body)],
    );
    // The other side adds a `moved` block of its own, and no use.
    let main = file("main.tf", ["# m\n", "# m\n", &format!("# m\n{moved}")]);
    silent("only a moved block", &[resource(), main]);
}

#[test]
fn a_use_that_was_broken_before_is_silent() {
    for (path, before, body, removed) in [
        ("main.tf", CALL, USE_ID, child()),
        ("main.tf", "# m\n", USE_WEB, resource()),
    ] {
        let both = output(before, body);
        let more = format!("{both}\n# x\n");
        let old = file(path, [&both, &both, &more]);
        silent("in base", &[removed.clone(), old]);
        // The removing side has a use too, or both edits.
        let own = file("own.tf", ["", &output("", body), ""]);
        let adds = adds_output(path, before, body);
        silent("in the remover", &[removed.clone(), adds.clone(), own]);
        let unchanged = repo("other.tf", &output("", body));
        silent_in("in an unchanged file", &unchanged, &[removed.clone(), adds]);
        let alone = file(path, [before, &both, before]);
        silent("one side", &[removed, alone]);
    }
}

#[test]
fn a_use_that_may_fail_is_silent() {
    for body in [
        "  value = try(module.n.id, null)\n",
        "  value = can(module.n.id)\n",
        "  depends_on = [module.n.id]\n",
        "  value = <<EOT\n${module.n.id}\nEOT\n",
        "  value = module.n\n",
        "  value = module.n[0].id\n",
        "  # module.n.id\n  value = 1\n",
        "  value = \"module.n.id\"\n",
    ] {
        silent(body, &[child(), adds_output("main.tf", CALL, body)]);
    }
    for body in [
        "  value = try(null_resource.web.id, null)\n",
        "  value = can(null_resource.web.id)\n",
        "  depends_on = [null_resource.web]\n",
        "  value = \"null_resource.web.id\"\n",
    ] {
        silent(body, &[resource(), adds_output("main.tf", "# m\n", body)]);
    }
}

#[test]
fn a_counted_module_is_silent() {
    for count in ["count = 1", "for_each = {}"] {
        let call = CALL.replace("}\n", &format!("  {count}\n}}\n"));
        let cases = [child(), adds_output("main.tf", &call, USE_ID)];
        silent(count, &cases);
    }
}

#[test]
fn a_name_that_is_still_declared_is_silent() {
    silent_in("output", &repo("n/out.tf", ID), &output_case());
    silent_in("resource", &repo("other.tf", WEB), &resource_case());
    silent_with(&output_case(), file("n/out.tf", ["", ID, ""]));
    silent_with(&resource_case(), file("other.tf", ["", WEB, ""]));
}

#[test]
fn an_unclear_directory_is_silent() {
    for path in ["x.tf.json", "override.tf", "x_override.tf", "x.tofu"] {
        silent_in(path, &repo(path, ""), &output_case());
        silent_in(path, &repo(path, ""), &resource_case());
        silent_with(&output_case(), file(path, ["", "", "{}\n"]));
    }
    for path in ["n/x.tf.json", "n/override.tf", "n/x_override.tf"] {
        silent_in(path, &repo(path, ""), &output_case());
        silent_with(&output_case(), file(path, ["", "", "{}\n"]));
    }
    for path in ["other.tf", "n/other.tf"] {
        silent_in(path, &repo(path, "x {"), &output_case());
        let unread = Repo {
            files: vec![(path, None)],
            ..Repo::default()
        };
        silent_in(path, &unread, &output_case());
        let big = format!("# {}\n", "x".repeat(MAX_FILE_BYTES));
        silent_with(&output_case(), file(path, ["", "", &big]));
    }
    let unlisted = Repo {
        unlisted: true,
        ..Repo::default()
    };
    for cases in [output_case(), resource_case()] {
        silent_in("not listed", &unlisted, &cases);
        for side in SIDES {
            assert_eq!(found_in(&cases, None, side), [], "no repository");
        }
    }
}

#[test]
fn an_unclear_call_is_silent() {
    silent_in("two calls", &repo("other.tf", CALL), &output_case());
    let cases = [child(), adds_output("main.tf", "# m\n", USE_ID)];
    silent("no call", &cases);
    // The removing side moved the module and its call.
    let moved = CALL.replace("./n", "./m");
    let cases = [
        file("n/main.tf", [ID, "", ID]),
        file("m/main.tf", ["", ID, ""]),
        file("main.tf", [CALL, &moved, CALL]),
        adds_output("out.tf", "# m\n", USE_ID),
    ];
    silent("moved", &cases);
    // The adding side used the output of another module.
    let cases = [
        child(),
        file("main.tf", [&moved, CALL, &moved]),
        adds_output("out.tf", "# m\n", USE_ID),
    ];
    silent("called another module", &cases);
}

#[test]
fn the_repository_is_asked_only_for_a_finding() {
    let more = format!("{ID}{IDENT}");
    let site = format!("{WEB}{SITE}");
    for cases in [
        // Nothing lost.
        vec![
            file("n/main.tf", [ID, &more, ID]),
            adds_output("main.tf", CALL, USE_ID),
        ],
        vec![
            file("r.tf", [WEB, &site, WEB]),
            adds_output("main.tf", "# m\n", USE_WEB),
        ],
        // No use added.
        vec![
            child(),
            adds_output("main.tf", CALL, "  value = module.n.x\n"),
        ],
        vec![
            resource(),
            adds_output("main.tf", "# m\n", "  value = null_resource.x.id\n"),
        ],
    ] {
        let repo = Repo::default();
        silent_in("cost", &repo, &cases);
        assert_eq!(repo.asked.get(), 0, "{cases:?}");
    }
    for (cases, asked) in [(output_case(), 2), (resource_case(), 1)] {
        let repo = Repo::default();
        found_in(&cases, Some(&repo), MergeSide::Ours);
        assert_eq!(repo.asked.get(), asked);
    }
}
