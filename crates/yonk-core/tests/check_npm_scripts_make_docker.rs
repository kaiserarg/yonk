//! A new `npm run` in a recipe of the root `Makefile` or a `RUN` of the root
//! `Dockerfile`, of a `package.json` script the other side renamed or removed
//! (bead yonk-1lp83.376). Every case runs with the removal on either side.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const PACKAGE: &str = "package.json";
const MAKEFILE: &str = "Makefile";
const DOCKERFILE: &str = "Dockerfile";

/// One file: its path, and its text in base, on the side that removes the
/// script and on the side that adds the use (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
    /// The merged text, if not Git's own merge.
    merged: Option<String>,
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path: path.to_string(),
        base,
        remover,
        adder,
        merged: None,
    }
}

/// A file only the adding side has.
fn added(path: &str, text: &str) -> File {
    file(path, "", "", text)
}

/// A `package.json` with these scripts, far enough apart to merge.
fn package(scripts: &[(&str, &str)]) -> String {
    package_with(scripts, "")
}

fn package_with(scripts: &[(&str, &str)], more: &str) -> String {
    let lines: Vec<String> = scripts
        .iter()
        .map(|(name, command)| format!("    \"{name}\": \"{command}\""))
        .collect();
    format!(
        "{{\n  \"name\": \"x\",\n{more}  \"scripts\": {{\n{}\n  }}\n}}\n",
        lines.join(",\n")
    )
}

const BUILD: (&str, &str) = ("build", "tsc -p .");
const COMPILE: (&str, &str) = ("compile", "tsc -p .");
const LINT: (&str, &str) = ("lint", "eslint .");
const FMT: (&str, &str) = ("fmt", "prettier .");
const TEST: (&str, &str) = ("test", "vitest");

/// `package.json` at `path`, whose `build` the remover renames.
fn renamed_at(path: &str) -> File {
    let base = package(&[BUILD, LINT, FMT, TEST]);
    file(path, &base, &package(&[COMPILE, LINT, FMT, TEST]), &base)
}

fn renamed() -> File {
    renamed_at(PACKAGE)
}

/// Has empty files at `paths`, and records what is read.
#[derive(Default)]
struct Repo {
    paths: Vec<String>,
    reads: RefCell<Vec<String>>,
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().extend_from_slice(paths);
        let text = |p| self.paths.contains(p).then(String::new);
        paths.iter().map(text).collect()
    }
}

/// The findings with the removing side as ours, then as theirs. They must be
/// the same without a repository, which is asked for nothing.
fn run(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    run_with(name, files, |versions| {
        let repo = Repo::default();
        let found = check_merge_in(versions, &repo);
        assert_eq!(
            found,
            check_merge(versions),
            "{name}: the repository matters"
        );
        // The names that make prefers are asked for only for a finding in
        // `Makefile`. Other checks read other files.
        let reads = repo.reads.borrow();
        let asked = reads.iter().any(|p| p.ends_with("makefile"));
        let in_makefile = found.iter().any(|f| f.path.as_deref() == Some(MAKEFILE));
        assert_eq!(asked, in_makefile, "{name}: {reads:?}");
        found
    })
}

/// The findings of `check` with the removing side as ours, then as theirs.
fn run_with(
    name: &str,
    files: &[File],
    check: impl Fn(&[FileVersions]) -> Vec<Finding>,
) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|remover| {
        let sides: Vec<(&str, &str)> = files
            .iter()
            .map(|f| match remover {
                MergeSide::Ours => (f.remover.as_str(), f.adder.as_str()),
                MergeSide::Theirs => (f.adder.as_str(), f.remover.as_str()),
            })
            .collect();
        let merged: Vec<String> = files
            .iter()
            .zip(&sides)
            .map(|(f, (ours, theirs))| {
                f.merged.clone().unwrap_or_else(|| {
                    let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                    assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                    m.text
                })
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&sides)
            .zip(&merged)
            .map(|((f, (ours, theirs)), merged)| FileVersions {
                path: &f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (remover, check(&versions))
    })
}

/// Exactly one finding in `path` in both side orders. `{R}` and `{A}` in
/// `message` are the removing and the adding side. `yonk check` exits 2 for
/// every kind but `BothEdited`.
fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    assert_one(name, run(name, files), path, message);
}

fn assert_one(name: &str, runs: [(MergeSide, Vec<Finding>); 2], path: &str, message: &str) {
    assert_symbol(name, runs, path, "build", message);
}

/// [`assert_one`] for a lost script called `symbol`.
fn assert_symbol(
    name: &str,
    runs: [(MergeSide, Vec<Finding>); 2],
    path: &str,
    symbol: &str,
    message: &str,
) {
    for (remover, found) in runs {
        let (r, a) = match remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(remover),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        assert_eq!(found, [want], "{name}, {remover:?} removes");
    }
}

fn assert_quiet(name: &str, files: &[File]) {
    for (remover, found) in run(name, files) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

const RULE_Y: &str = "{R} renamed the script `build` to `compile` in package.json, but {A} added `npm run build` to the rule `y`";
const RUN: &str = "{R} renamed the script `build` to `compile` in package.json, but {A} added `npm run build` to a `RUN` in Dockerfile";

const MAKE_BASE: &str = "x:\n\techo\n";

/// The rename, and a rule `y` with these recipe lines added to `Makefile`.
fn with_recipe(recipe: &str) -> Vec<File> {
    with_makefile(&format!("{MAKE_BASE}\ny:\n{recipe}\n"))
}

fn with_makefile(text: &str) -> Vec<File> {
    vec![renamed(), file(MAKEFILE, MAKE_BASE, MAKE_BASE, text)]
}

/// The rename, and these lines added below `FROM node:22` in `Dockerfile`.
fn with_docker(lines: &str) -> Vec<File> {
    let base = "FROM node:22\n";
    let text = format!("{base}{lines}\n");
    vec![renamed(), file(DOCKERFILE, base, base, &text)]
}

/// `package.json` as in the bead: `build` becomes `compile`, or is removed.
fn bead_package(new: &str) -> File {
    let base = "{\n  \"name\": \"x\",\n  \"scripts\": {\n    \"build\": \"echo 1\"\n  }\n}\n";
    file(
        PACKAGE,
        base,
        &base.replace("    \"build\": \"echo 1\"\n", new),
        base,
    )
}

#[test]
fn reports_the_cases_of_the_bead() {
    let makefile = file(
        MAKEFILE,
        "x:\n\techo\n",
        "x:\n\techo\n",
        "x:\n\techo\n\ny:\n\tnpm run build\n",
    );
    let dockerfile = file(
        DOCKERFILE,
        "FROM node:22\n",
        "FROM node:22\n",
        "FROM node:22\nRUN npm run build\n",
    );
    for (new, change) in [
        (
            "    \"compile\": \"echo 1\"\n",
            "renamed the script `build` to `compile` in",
        ),
        ("", "removed the script `build` from"),
    ] {
        for (f, place) in [
            (&makefile, "the rule `y`"),
            (&dockerfile, "a `RUN` in Dockerfile"),
        ] {
            let message =
                format!("{{R}} {change} package.json, but {{A}} added `npm run build` to {place}");
            let files = [bead_package(new), f.clone()];
            assert_found(&message, &files, &f.path, &message);
        }
    }
}

#[test]
fn reports_recipes_that_run_the_lost_script() {
    for recipe in [
        "\t@npm run build",
        "\t+ @npm run build",
        "\tnpm ci && npm run build",
        "\tNODE_ENV=production npm run build # why",
        "\tnpm ci && \\\n\t  npm run build",
        "\tnpm run \\\n\tbuild",
        "\tcd app && npm ci\n\tnpm run build",
        "\techo\n\n# comment\n\tnpm run build",
        "\t-rm -f x\n\tnpm run build",
        "\tnpx concurrently \"npm run build\" \"npm run lint\"",
    ] {
        assert_found(recipe, &with_recipe(recipe), MAKEFILE, RULE_Y);
    }
}

#[test]
fn reports_in_every_layout_of_a_makefile() {
    for before in [
        "SHELL := /bin/bash\nexport A = b\nexport\n",
        ".PHONY: x y\n",
        "ifeq ($(A),b)\nC = d\nelse\nC := e\nendif\n",
        "V = a \\\n  b\n$(V): %: %.c ; echo\n",
        "z: A := b\n",
    ] {
        let text = format!("{before}{MAKE_BASE}\ny: x\n\tnpm run build\n");
        let base = format!("{before}{MAKE_BASE}");
        let files = [renamed(), file(MAKEFILE, &base, &base, &text)];
        assert_found(before, &files, MAKEFILE, RULE_Y);
    }
}

#[test]
fn reports_runs_with_the_root_package() {
    for lines in [
        "run npm run build",
        "RUN npm ci && npm run build",
        "RUN npm ci && \\\n  # why\n\n  npm run build",
        "RUN --mount=type=cache,target=/root/.npm npm run build",
        "RUN apt-get update\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nRUN npm run build",
        "WORKDIR app\nCOPY . .\nRUN npm run build",
        "WORKDIR /app\nCOPY package.json yarn.lock* ./\nRUN npm ci\nCOPY tsconfig.json ./\nRUN npm run build",
        "WORKDIR /app\nCOPY package*.json ./\nCOPY src ./src\nRUN npm run build",
        "WORKDIR /app\nCOPY package.json package.json\nRUN npm run build",
        "WORKDIR /app\nCOPY --chown=node:node package.json .\nRUN npm run build",
        "COPY . /app\nWORKDIR /app\nRUN npm run build",
        "ADD . /app/\nWORKDIR /app/\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nCOPY --from=x /app/node_modules ./node_modules\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nFROM node:22 AS other\nWORKDIR /x\nRUN ls\nFROM node:22\nRUN npm run build",
    ] {
        assert_found(lines, &with_docker(lines), DOCKERFILE, RUN);
    }
    let base = "FROM --platform=linux/amd64 node:22 AS Deps\nWORKDIR /app\nCOPY . .\nRUN npm ci\n";
    let text = format!("{base}FROM deps\nRUN npm run build\n");
    let files = [renamed(), file(DOCKERFILE, base, base, &text)];
    assert_found("a stage from a stage", &files, DOCKERFILE, RUN);
    let mut files = with_docker("RUN npm ci && \\\n  npm run build");
    let f = &mut files[1];
    for text in [&mut f.base, &mut f.remover, &mut f.adder] {
        *text = text.replace('\n', "\r\n");
    }
    assert_found("CRLF", &files, DOCKERFILE, RUN);
}

#[test]
fn quiet_on_recipes_in_doubt() {
    for recipe in [
        "\tcd app && npm run build",
        "\tnpm run build $(X)",
        "\t$(X) npm run build",
        "\tnpm --prefix $$X run build",
        "\t-npm run build",
        "\t-@npm run build",
        "\t@-npm run build",
        "\t@ - npm run build",
        "\tnpm run build --if-present",
        "\tnpm run --if-present build",
        "\tnpm run build || true",
        "\tnpm run build; echo",
        "\tnpm run build | tee log",
        "\tnpm run build &",
        "\t! npm run build",
        "\tif true; then npm run build; fi",
        "\t[ -f x ] && npm run build",
        "\t(npm run build)",
        "\techo npm run build",
        "\t# npm run build",
        "\tnpm run build -w app",
        "\tcp app/package.json . && npm run build",
        "\tgit checkout v1\n\tnpm run build",
        "ifdef A\n\tnpm run build\nendif",
    ] {
        assert_quiet(recipe, &with_recipe(recipe));
    }
}

#[test]
fn quiet_on_makefiles_in_doubt() {
    let rule = "y:\n\tnpm run build\n";
    for text in [
        format!(".ONESHELL:\n{MAKE_BASE}{rule}"),
        format!(".IGNORE:\n{MAKE_BASE}{rule}"),
        format!(".RECIPEPREFIX = >\n{MAKE_BASE}{rule}"),
        format!(".SHELLFLAGS = -c\n{MAKE_BASE}{rule}"),
        format!("MAKEFLAGS += -i\n{MAKE_BASE}{rule}"),
        format!("include a.mk\n{MAKE_BASE}{rule}"),
        format!("-include a.mk\n{MAKE_BASE}{rule}"),
        format!("sinclude a.mk\n{MAKE_BASE}{rule}"),
        format!("SHELL = /usr/bin/python3\n{MAKE_BASE}{rule}"),
        format!("y: SHELL = /usr/bin/python3\n{MAKE_BASE}{rule}"),
        format!("export npm_config_prefix = app\n{MAKE_BASE}{rule}"),
        format!("$(eval $(call f,a))\n{MAKE_BASE}{rule}"),
        format!("define f\necho\nendef\n{MAKE_BASE}{rule}"),
        format!("override define f\necho\nendef\n{MAKE_BASE}{rule}"),
        format!("{MAKE_BASE}package.json: x\n\techo\n{rule}"),
        format!("{MAKE_BASE}<<<<<<< a\n{rule}"),
        format!("{MAKE_BASE}ifdef A\n{rule}"),
        format!("{MAKE_BASE}{rule}endif\n"),
        format!("{MAKE_BASE}y: ; npm run build\n"),
        format!("{MAKE_BASE}A = b\n\tnpm run build\n"),
        format!("{MAKE_BASE}y:\n  npm run build\n"),
        format!("{MAKE_BASE}{rule}").replace('\n', "\r\n"),
    ] {
        let mut files = with_makefile(&text);
        files[1].merged = Some(text.clone());
        assert_quiet(&text, &files);
    }
}

#[test]
fn quiet_when_make_reads_another_file() {
    for path in ["GNUmakefile", "makefile"] {
        let mut files = with_recipe("\tnpm run build");
        let found = run_with(path, &files, |versions| {
            let repo = Repo {
                paths: vec![path.to_string()],
                ..Repo::default()
            };
            check_merge_in(versions, &repo)
        });
        assert!(found.iter().all(|(_, found)| found.is_empty()), "{found:?}");
        files.push(added(path, "z:\n\techo\n"));
        assert_quiet(path, &files);
        // Deleted by the merge, though the repository may still have it.
        files[2] = file(path, "z:\n\techo\n", "", "z:\n\techo\n");
        let found = run_with(path, &files, |versions| {
            let repo = Repo {
                paths: vec![path.to_string()],
                ..Repo::default()
            };
            check_merge_in(versions, &repo)
        });
        assert_one(path, found, MAKEFILE, RULE_Y);
    }
}

#[test]
fn quiet_on_dockerfiles_in_doubt() {
    for lines in [
        "WORKDIR /app\nRUN npm run build",
        "COPY app ./\nRUN npm run build",
        "COPY app/package.json ./\nRUN npm run build",
        "COPY . .\nCOPY app ./\nRUN npm run build",
        "COPY . .\nCOPY package.prod.json ./package.json\nRUN npm run build",
        "COPY . .\nCOPY $X ./\nRUN npm run build",
        "COPY . .\nCOPY --parents app ./\nRUN npm run build",
        "COPY . .\nCOPY --exclude=x . ./\nRUN npm run build",
        "COPY . .\nCOPY [\"app\", \"./\"]\nRUN npm run build",
        "COPY . .\nCOPY ../app ./\nRUN npm run build",
        "COPY . .\nCOPY app ../\nRUN npm run build",
        "COPY . .\nADD https://x.org/a.json ./\nRUN npm run build",
        "COPY . .\nADD a.tar.gz ./\nRUN npm run build",
        "COPY package.json /app\nWORKDIR /app\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nWORKDIR /app/web\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nWORKDIR web\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nWORKDIR $X\nRUN npm run build",
        "WORKDIR /app\nCOPY . .\nCOPY --from=x /y ./\nRUN npm run build",
        "COPY --from=x /y ./\nRUN npm run build",
        "RUN --mount=type=bind,source=app,target=. npm run build",
        "RUN --mount=target=. npm run build",
        "RUN --other npm run build",
        "RUN <<EOF\nnpm run build\nEOF",
        "RUN cd app && npm run build",
        "RUN npm run build --if-present",
        "RUN npm run build || true",
        "RUN npm run build; echo",
        "RUN npm run build | tee log",
        "RUN npm run build $X",
        "RUN [\"npm\", \"run\", \"build\"]",
        "RUN git clone https://x.org/a . && npm run build",
        "RUN npx degit a/b .\nRUN npm run build",
        "RUN curl -O https://x.org/a.tgz && tar xf a.tgz\nRUN npm run build",
        "COPY . .\nRUN npm pkg set scripts.build=x\nRUN npm run build",
        "CMD npm run build",
        "# RUN npm run build",
        "ONBUILD RUN npm run build",
        "SHELL [\"bash\", \"-c\"]\nRUN npm run build",
        "ENV npm_config_prefix=app\nRUN npm run build",
        "{{ x }}\nRUN npm run build",
        "FROM $X\nRUN npm run build",
        "FROM node:22-onbuild\nRUN npm run build",
        "FROM a b\nRUN npm run build",
    ] {
        assert_quiet(lines, &with_docker(lines));
    }
    let text = "# escape=`\nFROM node:22\nRUN npm run build\n";
    assert_quiet("escape", &[renamed(), added(DOCKERFILE, text)]);
    let text = "RUN npm run build\nFROM node:22\n";
    assert_quiet("no stage", &[renamed(), added(DOCKERFILE, text)]);
}

#[test]
fn quiet_when_the_removing_side_was_broken_before() {
    for old in [
        "npm run build",
        "-npm run build",
        "$(NPM) run build",
        "npm run \\\n\t  build",
        "cd app && npm run build",
    ] {
        let base = format!("a:\n\t{old}\n\nb:\n\techo\n");
        let text = format!("{base}\ny:\n\tnpm run build\n");
        let files = [renamed(), file(MAKEFILE, &base, &base, &text)];
        assert_quiet(old, &files);
    }
    for old in [
        "RUN npm run build",
        "CMD [\"npm\", \"run\", \"build\"]",
        "RUN npm run build || true",
    ] {
        let base = format!("FROM node:22 AS a\n{old}\n");
        let text = format!("{base}FROM node:22\nRUN npm run build\n");
        let files = [renamed(), file(DOCKERFILE, &base, &base, &text)];
        assert_quiet(old, &files);
    }
    // The other file still runs it on the side that removed it.
    let mut files = with_recipe("\tnpm run build");
    let docker = "FROM node:22\nRUN npm run build\n";
    files.push(file(DOCKERFILE, docker, docker, docker));
    assert_quiet("the other file", &files);
}

#[test]
fn quiet_without_a_change_on_both_sides() {
    let make = format!("{MAKE_BASE}\ny:\n\tnpm run build\n");
    let docker = "FROM node:22\nRUN npm run build\n";
    for (path, base, text) in [
        (MAKEFILE, MAKE_BASE, make.as_str()),
        (DOCKERFILE, "FROM node:22\n", docker),
    ] {
        let rename = renamed();
        let kept = file(PACKAGE, &rename.base, &rename.base, &rename.base);
        let use_added = file(path, base, base, text);
        assert_quiet(
            "already in base",
            &[rename.clone(), file(path, text, text, text)],
        );
        assert_quiet("only the use", &[kept, use_added.clone()]);
        assert_quiet(
            "only the rename",
            &[rename.clone(), file(path, base, base, base)],
        );
        assert_quiet("one side", &[rename.clone(), file(path, base, text, base)]);
        let nested = renamed_at("app/package.json");
        assert_quiet("another package", &[nested, use_added.clone()]);
        let nested = file(&format!("app/{path}"), base, base, text);
        assert_quiet("another directory", &[rename, nested]);
    }
}

#[test]
fn never_panics_on_a_part_of_a_file() {
    let make = "SHELL := /bin/bash\nifeq ($(A),é)\nB ?= c\nendif\n.PHONY: y\ny: x ; echo \\\n\té\n\t@-npm ci && \\\n\tnpm run build # ü\n\t@npm run build\n";
    let docker = "# syntax=é\nARG A=1\nFROM --platform=$B node:22 AS é\nWORKDIR /é/a\nCOPY --chown=a:b package*.json ./ü/\nCOPY --from=é /a/node_modules node_modules\nADD . /é/a/\nRUN --mount=type=cache,target=/é npm ci && \\\n  # ö\n  npm run build\nFROM é\nRUN npm run build\n";
    for (path, text) in [(MAKEFILE, make), (DOCKERFILE, docker)] {
        for text in [text.to_string(), text.replace('\n', "\r\n")] {
            for (end, _) in text.char_indices() {
                // With the name, or the file is not read.
                for more in ["", "\n# build", " build"] {
                    let part = format!("{}{more}", &text[..end]);
                    run_with(path, &[renamed(), added(path, &part)], check_merge);
                }
            }
        }
    }
}
