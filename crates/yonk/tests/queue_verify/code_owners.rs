//! A ruleset that requires a code owner's approval (`action/queue/codeowners.sh`).
//!
//! The GitHub in here is a fake, written from GitHub's reference, and nothing of
//! this was tried on GitHub. What a person should try, in a scratch repository of
//! an organization, with the queue workflow of the guide and a ruleset on `main`
//! that has "Require review from Code Owners":
//!
//! 1. `/one/ @PERSON` in `.github/CODEOWNERS`, and a pull request by someone else
//!    that changes `one/a`. Label it before PERSON approves: GitHub's own
//!    `reviewDecision` or the queue sends it back. Label it after: it lands.
//! 2. `/two/ @ORG/TEAM`, approved by a member of TEAM. Does the workflow's own
//!    token see the team (`onBehalfOf` of a review)? If not, the queue says "GitHub
//!    doesn't show the reviewers' teams" or asks for the team's approval. Then the
//!    same with the token of an app that may read the organization's members.
//! 3. The same where the member was not asked for a review on behalf of TEAM, and
//!    where they are in two teams.
//! 4. No CODEOWNERS at all: does GitHub answer `null` for the file, without an
//!    error? And is the `mode` of a plain file 33188?
//! 5. A pull request that renames a file out of `/one/`, and one with more than
//!    100 files.
//! 6. A line that GitHub marks as an error in its view of CODEOWNERS.

use super::*;

impl World {
    /// The REST list of files, for `N/files?per_page=100`: as GitHub, with the
    /// head in the address of each file that is still there.
    pub fn renamed(&self, rest: &str) -> Value {
        let n: u64 = rest.strip_suffix("/files?per_page=100").unwrap().parse().unwrap();
        let head = self.pulls[&n]["headRefOid"].as_str().unwrap();
        let files = self.files[&n].iter().map(|(kind, name, old)| {
            let mut file = json!({
                "filename": name, "status": kind.to_lowercase(),
                "contents_url": format!("https://api/contents/x?ref={head}"),
            });
            if *kind == "RENAMED" && !old.is_empty() {
                file["previous_filename"] = json!(old);
            }
            file
        });
        // A rename without its old name is left out.
        let files = files.filter(|f| f["status"] != "renamed" || f["previous_filename"].is_string());
        files.collect()
    }

    /// The GraphQL requests of `codeowners.sh`.
    pub fn about_owners(&self, request: &Value) -> Value {
        let (query, vars) = (request["query"].as_str().unwrap(), &request["variables"]);
        if query.contains("CODEOWNERS") {
            let rev = vars["ref"].as_str().unwrap();
            let file = |path: &str| self.file(rev, path);
            let target = json!({
                "a": file(".github/CODEOWNERS"), "b": file("CODEOWNERS"), "c": file("docs/CODEOWNERS"),
            });
            return json!({"data": {"repository": {"ref": {"target": target}}}});
        }
        let n = vars["pr"].as_u64().unwrap();
        let mut pull = self.pulls[&n].clone();
        if query.contains("onBehalfOf") {
            if self.hide_teams {
                // The field can't be null, so the whole review is.
                pull["latestOpinionatedReviews"] = json!({"nodes": [null]});
                let error = json!({"type": "FORBIDDEN", "message": "Resource not accessible by integration"});
                return json!({
                    "data": {"repository": {"pullRequest": pull}}, "errors": [error],
                });
            }
            return json!({"data": {"repository": {"pullRequest": pull}}});
        }
        assert!(query.contains("changeType"), "{query}");
        let from: usize = vars["after"].as_str().map_or(0, |after| after.parse().unwrap());
        let files = &self.files[&n];
        let page = files.iter().skip(from).take(100);
        let page: Vec<Value> = page.map(|(kind, name, _)| json!({"path": name, "changeType": kind})).collect();
        let end = from + page.len();
        // GitHub lists no more than 3000.
        let more = end < files.len().min(3000);
        pull["changedFiles"] = json!(files.len());
        pull["files"] = json!({
            "pageInfo": {"hasNextPage": more, "endCursor": end.to_string()}, "nodes": page,
        });
        json!({"data": {"repository": {"pullRequest": pull}}})
    }

    /// The tree entry of `path` at `rev` in the repository, or null.
    fn file(&self, rev: &str, path: &str) -> Value {
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            let out = git.arg("-C").arg(&self.origin).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", text(&out));
            out.stdout
        };
        let entry = String::from_utf8(git(&["ls-tree", rev, "--", path])).unwrap();
        let Some((mode, rest)) = entry.split_once(' ') else {
            return Value::Null;
        };
        let blob = git(&["cat-file", "-p", rest.split(['\t', ' ']).nth(1).unwrap()]);
        json!({
            "mode": u32::from_str_radix(mode, 8).unwrap(), "type": "blob",
            "object": {
                // About what GitHub shows of a file.
                "text": String::from_utf8(blob.clone()).ok(),
                "byteSize": blob.len(), "isTruncated": blob.len() > 500_000,
            },
        })
    }
}

/// An approval of `commit` by `login`, who can push, on behalf of `teams`.
fn approval(login: &str, commit: &str, teams: &[&str]) -> Value {
    let mut review = review(login, "APPROVED", commit, true);
    review["author"]["__typename"] = json!("User");
    let teams: Vec<Value> = teams.iter().map(|t| json!({"combinedSlug": t})).collect();
    review["onBehalfOf"] = json!({"pageInfo": {"hasNextPage": false}, "nodes": teams});
    review
}

/// Pull request 1 by `zoe` changes `files`, with `owners` in CODEOWNERS of main
/// and a ruleset that wants a code owner.
fn setup(name: &str, owners: Option<&str>, files: &[&str]) -> Option<Fixture> {
    let f = Fixture::with_gh(name)?;
    if let Some(owners) = owners {
        on_main(&f, "CODEOWNERS", owners);
    }
    f.pull(1, "one.txt");
    let mut world = f.world();
    world.rules = json!([rule(json!({"require_code_owner_review": true}))]);
    world.pulls.get_mut(&1).unwrap()["author"] = json!({"login": "zoe"});
    let files = files.iter().map(|name| ("MODIFIED", name.to_string(), ""));
    world.files.insert(1, files.collect());
    drop(world);
    Some(f)
}

/// Commit `text` as `path` to main.
fn on_main(f: &Fixture, path: &str, text: &str) {
    f.git(&["checkout", "-q", "--detach", "origin/main"]);
    let file = f.tmp.join("clone").join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    f.git(&["add", "-A"]);
    f.git(&["commit", "-q", "--allow-empty", "-m", path]);
    f.git(&["push", "-q", "origin", "HEAD:main"]);
    f.git(&["fetch", "-q", "origin"]);
}

fn set_reviews(f: &Fixture, nodes: &[Value]) {
    f.world().pulls.get_mut(&1).unwrap()["latestOpinionatedReviews"] = reviews(nodes);
}

/// What `verify.sh` says against pull request 1, or "" if it may land.
fn refusal(f: &Fixture) -> String {
    let head = f.world().pulls[&1]["headRefOid"].clone();
    let asked = f.tmp.join("asked.json");
    std::fs::write(&asked, json!({"target": "main", "entries": [{"pr": 1, "head": head}]}).to_string()).unwrap();
    let mut bash = f.command("bash");
    bash.args(["-c", SCRIPT]).stdin(std::fs::File::open(asked).unwrap());
    let out = bash.output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(out.stderr.is_empty(), "{}", text(&out));
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    match answer["drop"].as_array().unwrap().as_slice() {
        [] => String::new(),
        [drop] => {
            assert_eq!((&drop["pr"], &drop["head"]), (&json!(1), &head));
            drop["reason"].as_str().unwrap().to_string()
        }
        more => panic!("{more:?}"),
    }
}

#[test]
fn a_code_owners_approval_is_needed_to_land() {
    let Some(f) = setup("owner-lands", Some("* @Bob\n"), &["one.txt"]) else {
        return;
    };
    let head = f.world().pulls[&1]["headRefOid"].as_str().unwrap().to_string();
    set_reviews(&f, &[approval("ann", &head, &[])]);
    let (_, said) = f.run(&[]);
    let why = "ejected #1: not confirmed: it needs the approval of code owner `@Bob` for `one.txt`\n";
    assert!(said.contains(why), "{said}");
    assert!(f.tested().is_empty() && !f.on_main("one.txt"), "{said}");

    f.enqueue(1, &head);
    set_reviews(&f, &[approval("bob", &head, &[])]);
    let (code, said) = f.run(&[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("landed #1 as "), "{said}");
}

/// The approvals, one rule at a time. `*` is the only pattern.
#[test]
fn only_the_right_approval_counts() {
    let Some(f) = setup("owner-who", Some("* @zoe\n"), &["a.txt"]) else {
        return;
    };
    let head = f.world().pulls[&1]["headRefOid"].as_str().unwrap().to_string();
    let old = "a".repeat(40);
    let by = |login, teams: &[&str]| vec![approval(login, &head, teams)];
    let mut app = approval("bob", &head, &[]);
    app["author"]["__typename"] = json!("Bot");
    let mut guest = approval("bob", &head, &["org/web"]);
    guest["authorCanPushToRepository"] = json!(false);
    let needs = |who: &str| format!("it needs the approval of code owner {who} for `a.txt`");
    for (owners, reviews, want) in [
        ("@bob", vec![], needs("`@bob`")),
        ("@bob", vec![app], needs("`@bob`")),
        ("@bob @org/web", vec![guest], needs("`@bob` or `@org/web`")),
        ("@ann @bob", by("bob", &[]), String::new()),
        ("@a @b @c @d @e", by("bob", &[]), needs("`@a` or `@b` or `@c` or 2 more")),
        // The author is the only owner.
        ("@zoe", by("bob", &[]), needs("`@zoe`") + " (not by its author)"),
        ("@zoe", by("zoe", &[]), needs("`@zoe`") + " (not by its author)"),
        ("@org/web", by("zoe", &["org/web"]), needs("`@org/web`")),
        ("@Org/Web", by("bob", &["org/api", "org/web"]), String::new()),
        ("@org/web", by("bob", &["org/web-2"]), needs("`@org/web`")),
        ("@org/web", by("bob", &[]), needs("`@org/web`")),
        // A login that is the name of a team.
        ("@org/web", by("web", &[]), needs("`@org/web`")),
        ("@bob b@example.com", by("bob", &[]), String::new()),
        (
            "b@example.com",
            by("bob", &[]),
            "can't tell if `b@example.com` approved `a.txt`: \
             an e-mail address doesn't say whose review it is".into(),
        ),
    ] {
        on_main(&f, "CODEOWNERS", &format!("* {owners}\n"));
        set_reviews(&f, &reviews);
        assert_eq!(refusal(&f), want, "{owners}, {reviews:?}");
    }

    // Approvals of an older commit, without and with "dismiss stale".
    on_main(&f, "CODEOWNERS", "a.txt @bob\nb.txt @org/web\n");
    let stale = [approval("bob", &old, &["org/web"])];
    for (file, who) in [("a.txt", "@bob"), ("b.txt", "@org/web")] {
        f.world().files.insert(1, vec![("MODIFIED", file.into(), "")]);
        set_reviews(&f, &stale);
        f.world().rules = json!([rule(json!({"require_code_owner_review": true}))]);
        assert_eq!(refusal(&f), "");
        let fresh = json!({"require_code_owner_review": true, "dismiss_stale_reviews_on_push": true});
        f.world().rules = json!([rule(fresh)]);
        let want = format!("it needs the approval of code owner `{who}` for `{file}`");
        assert_eq!(refusal(&f), want);
    }

    // GitHub has to agree.
    set_reviews(&f, &by("bob", &["org/web"]));
    assert_eq!(refusal(&f), "");
    f.world().pulls.get_mut(&1).unwrap()["reviewDecision"] = json!("REVIEW_REQUIRED");
    assert_eq!(refusal(&f), "GitHub says that it still needs a review");
}

#[test]
fn a_team_that_the_token_may_not_see_is_no_approval() {
    let owners = "* @org/web\nb.txt @bob @org/web\n";
    let Some(f) = setup("owner-hidden", Some(owners), &["a.txt"]) else {
        return;
    };
    let head = f.world().pulls[&1]["headRefOid"].as_str().unwrap().to_string();
    set_reviews(&f, &[approval("bob", &head, &["org/web"])]);
    f.world().hide_teams = true;
    let why = "can't tell if `@org/web` approved `a.txt`: GitHub doesn't show the reviewers' teams";
    assert_eq!(refusal(&f), why);
    // A person who is an owner too is enough.
    f.world().files.insert(1, vec![("MODIFIED", "b.txt".into(), "")]);
    assert_eq!(refusal(&f), "");
}

/// Which line a file belongs to. `bob` approved, so a file of `@ann` is refused.
#[test]
fn the_last_line_that_matches_counts() {
    let Some(f) = setup("owner-lines", None, &["a.txt"]) else {
        return;
    };
    let head = f.world().pulls[&1]["headRefOid"].as_str().unwrap().to_string();
    set_reviews(&f, &[approval("bob", &head, &[])]);
    // No CODEOWNERS.
    assert_eq!(refusal(&f), "");
    let line = |n: u32| format!("line {n} of `CODEOWNERS` can't be understood");
    // The text, files that are `@ann`'s, files that are not, and files for which
    // the line with this number leaves it open.
    type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a [&'a str], u32);
    let cases: &[Case] = &[
        ("* @ann\n*.js @bob #ann's @ann\r\n", &["a.txt", "x/b", ".c"], &["a.js", "x/y/a.js"], &[], 0),
        ("*.js @bob\n* @ann", &["a.js"], &[], &[], 0),
        // A file without an owner.
        ("/apps/ @ann\n/apps/github\n", &["apps/a", "apps/githu"], &["b", "apps/github", "apps/github/a/b", "x/apps/a"], &[], 0),
        ("docs/* @ann", &["docs/a.md"], &["docs/b/a.md", "x/docs/a.md", "docs"], &[], 0),
        ("apps/ @ann", &["apps/a", "x/apps/b/c"], &["apps", "x/apps", "myapps/a"], &[], 0),
        ("**/logs @ann", &["logs", "logs/a", "b/logs/c/d"], &["xlogs", "logs2/a"], &[], 0),
        ("a/**/z.c @ann", &["a/z.c", "a/b/c/z.c"], &["a/bz.c", "x/a/z.c"], &[], 0),
        ("/src/** @ann", &["src/a", "src/b/c"], &["src", "x/src/a"], &[], 0),
        ("/a.b+(c)|$^ @ann", &["a.b+(c)|$^"], &["aXb+(c)|$^", "a.b"], &[], 0),
        ("/f?o*r @ann", &["foor", "fxo-bar", "foor/in"], &["f/or", "fo/r", "x/foor", "FOOR"], &[], 0),
        ("/\u{e9}/* @ann", &["\u{e9}/\u{fc}"], &["e/a"], &[], 0),
        // Not clear, and a later line that settles it for its own files.
        ("* @bob\n!a @ann\n/b @bob\n/c @ann", &["c"], &["b"], &["a", "d"], 2),
        ("[ab].txt @ann", &[], &[], &["a.txt"], 1),
        ("# x\n\n\\#a @ann", &[], &[], &["b"], 3),
        ("/my\\ dir/ @ann", &[], &[], &["my dir/a"], 1),
        ("my dir/ @ann", &[], &[], &["my dir/a"], 1),
        ("/a ann", &[], &[], &["a"], 1),
        ("/a\u{a0}@ann", &[], &[], &["a"], 1),
        ("\u{feff}* @ann", &[], &[], &["a"], 1),
        (" /a @ann", &[], &[], &["a"], 1),
        ("/ @ann", &[], &[], &["a"], 1),
    ];
    for (owners, hers, others, open, n) in cases {
        on_main(&f, "CODEOWNERS", owners);
        let ask = |file: &str| {
            f.world().files.insert(1, vec![("ADDED", file.into(), "")]);
            refusal(&f)
        };
        for file in *hers {
            let want = format!("it needs the approval of code owner `@ann` for `{file}`");
            assert_eq!(ask(file), want, "{owners}");
        }
        for file in *others {
            assert_eq!(ask(file), "", "{owners}: {file}");
        }
        for file in *open {
            assert_eq!(ask(file), format!("can't tell who owns `{file}`: {}", line(*n)), "{owners}");
        }
    }
}

#[test]
fn codeowners_is_read_from_main_and_only_if_all_of_it_can_be() {
    let Some(f) = setup("owner-file", Some("* @ann\n"), &["CODEOWNERS"]) else {
        return;
    };
    // The pull request gives itself another owner, in the first place of all.
    f.git(&["checkout", "-q", "--detach", "origin/main"]);
    std::fs::create_dir(f.tmp.join("clone/.github")).unwrap();
    std::fs::write(f.tmp.join("clone/CODEOWNERS"), "* @bob\n").unwrap();
    std::fs::write(f.tmp.join("clone/.github/CODEOWNERS"), "* @bob\n").unwrap();
    let head = f.commit("three.txt");
    f.git(&["push", "-q", "origin", "HEAD:refs/heads/pull"]);
    f.world().pulls.get_mut(&1).unwrap()["headRefOid"] = json!(head);
    set_reviews(&f, &[approval("bob", &head, &[])]);
    let hers = "it needs the approval of code owner `@ann` for `CODEOWNERS`";
    assert_eq!(refusal(&f), hers);

    // .github/, then the root, then docs/.
    on_main(&f, "docs/CODEOWNERS", "* @bob\n");
    assert_eq!(refusal(&f), hers);
    on_main(&f, ".github/CODEOWNERS", "* @bob\n");
    assert_eq!(refusal(&f), "");
    // Another file is no help if the first one can't be read.
    let bad = |why| format!("can't tell who owns its files, from .github/CODEOWNERS: {why}");
    on_main(&f, ".github/CODEOWNERS", &"# long\n".repeat(80_000));
    assert_eq!(refusal(&f), bad("GitHub doesn't show all of its text"));
    on_main(&f, ".github/CODEOWNERS", &"# long\n".repeat(430_000));
    assert_eq!(refusal(&f), bad("it is over the 3 MB that GitHub reads"));
    f.git(&["rm", "-q", ".github/CODEOWNERS"]);
    std::fs::create_dir_all(f.tmp.join("clone/.github")).unwrap();
    std::os::unix::fs::symlink("../CODEOWNERS", f.tmp.join("clone/.github/CODEOWNERS")).unwrap();
    f.commit("link.txt");
    f.git(&["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(refusal(&f), bad("it is not a plain file"));
}

#[test]
fn every_file_of_the_pull_request_counts() {
    let Some(f) = setup("owner-files", Some("/own/ @ann\n"), &[]) else {
        return;
    };
    let head = f.world().pulls[&1]["headRefOid"].as_str().unwrap().to_string();
    set_reviews(&f, &[approval("bob", &head, &[])]);
    let hers = |file| format!("it needs the approval of code owner `@ann` for `{file}`");
    let many = |n: usize, last: &str| {
        let mut files: Vec<_> = (1..n).map(|i| ("ADDED", format!("f{i}"), "")).collect();
        files.push(("ADDED", last.to_string(), ""));
        files
    };
    for (files, want) in [
        (vec![], String::new()),
        (many(250, "x"), String::new()),
        (many(250, "own/a"), hers("own/a")),
        (
            many(3001, "own/a"),
            "can't tell who owns its 3001 files: GitHub doesn't list them all".into(),
        ),
        (vec![("DELETED", "own/gone".into(), "")], hers("own/gone")),
        (vec![("RENAMED", "own/new".into(), "old")], hers("own/new")),
        (vec![("RENAMED", "new".into(), "own/old")], hers("own/old")),
        (vec![("RENAMED", "new".into(), "old")], String::new()),
        (
            vec![("RENAMED", "new".into(), "")],
            "can't tell who owns its renamed files: GitHub doesn't say what each was called".into(),
        ),
        // Text that the shell, JSON or the lists could trip over.
        (vec![("ADDED", "own/\"$(id)\\ *".into(), "")], hers("own/\"$(id)\\ *")),
        (
            vec![("ADDED", "a\nown/b".into(), "")],
            "can't tell who owns `\"a\\nown/b\"`: its name has characters that can't be compared".into(),
        ),
    ] {
        let case = format!("{:?} of {}", files.last(), files.len());
        f.world().files.insert(1, files);
        assert_eq!(refusal(&f), want, "{case}");
    }
}
