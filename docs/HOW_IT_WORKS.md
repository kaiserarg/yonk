# How Yonk works

Yonk is a Git merge driver. Git hands it three versions of one file (the
common ancestor, ours and theirs) and Yonk writes back the merged file. Where
Git lines up the three versions line by line, Yonk lines them up function by
function, so two agents that edit different functions of one file stop
colliding just because their edits sit near each other.

This page explains what happens inside one `yonk merge` call, when Yonk gives
up and uses Git's line merge instead, and what it does to avoid a merge that
looks clean but is wrong. Every claim links to the code that implements it or
to the [benchmark](BENCHMARK.md). For the module map, see
[ARCHITECTURE.md](ARCHITECTURE.md); for how Yonk compares to other tools, see
[COMPARISON.md](COMPARISON.md).

## The short version

```mermaid
flowchart TD
    A["git calls: yonk merge --marker-size %L %O %A %B %P"] --> T{"One side unchanged,<br/>or both identical?"}
    T -- yes --> TR["Take it (Trivial)"]
    T -- no --> S{"Lockfile, manifest<br/>or changelog?"}
    S -- "yes, and understood" --> SD["Structured driver"]
    S -- "no, or not understood" --> L{"Language with<br/>an entity parser?"}
    L -- no --> FB["Git-style line merge<br/>(fallback)"]
    L -- yes --> P["Parse base, ours, theirs once"]
    P -- "syntax error, too large" --> FB
    P --> M["Match entities across the three versions"]
    M --> G{"Nothing added, deleted,<br/>moved or renamed, and<br/>git's line merge is clean?"}
    G -- yes --> GI["Return git's result byte for byte<br/>(GitIdentical)"]
    G -- no --> E["Merge entity by entity"]
    E -- "ambiguous" --> FB
    E -- clean --> V{"Result parses and keeps<br/>every block and statement?"}
    V -- no --> FB
    V -- yes --> D{"Git's merge is clean too,<br/>with another text?"}
    D -- no --> OUT["Clean merge (Entity)"]
    D -- "yes, and no check<br/>finds it broken" --> GT["Use git's text<br/>(git_text_taken)"]
    D -- "yes, but broken" --> YT["Yonk's text if the checks<br/>pass it, else a conflict"]
    E -- conflicts --> NW{"Is git's line merge clean,<br/>and not a false clean merge<br/>Yonk caught?"}
    NW -- yes --> GIT["Use git's result (EntityConflict)"]
    NW -- no --> C["Conflicts, scoped to the entities"]
```

The whole flow lives in
[`merge_files_report`](../crates/yonk-core/src/merge.rs). The CLI side (reading
the files, picking the conflict style, writing the result, the exit code) is
[`merge_cmd.rs`](../crates/yonk/src/merge_cmd.rs).

## Step by step

### 0. Git calls the driver

[`yonk setup`](../crates/yonk/src/setup.rs) (or `yonk init`) registers the
driver in Git config as `yonk merge --marker-size %L %O %A %B %P
--theirs-label=%Y` and routes
files to it through `.gitattributes`: one line for every extension of every
registered language pack (`*.ts`, `*.mts`, `*.cts`, `*.tsx`, `*.js`, `*.jsx`,
`*.mjs`, `*.cjs`, `*.py`, `*.pyi`, `*.go`, `*.rs` and `*.java`) and for every
pack file name, read from the pack registry
([`yonk_attr_text`](../crates/yonk/src/bench/replay.rs)) so a new pack is
routed without a second list to update, plus the lockfile and manifest names
the structured drivers handle
([`ATTR_PATTERNS`](../crates/yonk-core/src/structured/mod.rs)) and the
changelog globs (`CHANGELOG*`, `History*`, `NEWS*`, ...:
[`changelog::ATTR_PATTERNS`](../crates/yonk-core/src/structured/changelog.rs)). Files that no
attribute routes to Yonk never reach it; Git merges them as usual.

The `--theirs-label=%Y` in the driver command names the commit a cherry-pick
or rebase is applying, for the two merge-time rules that read other files of
the merge: the npm dependency check and the deleted-method rule (step 9). Git
2.44 and newer expand `%Y` to its label for the other side of the merge and
hand it to the driver as one argument. `git merge` also sets one
`GITHEAD_<commit>` variable naming the merged head, but rebase and cherry-pick
set none, so the label is how the driver learns which commit a pick replays.
Git labels a pick `<abbrev> (<subject>)` and appends `:path` when paths
differ. Yonk resolves the prefix against objects, ignoring refs, and requires
exactly one matching commit.

With a literal `%Y` from older Git, a driver command without the argument,
or `git rebase --apply` (which labels with the bare subject), the driver
reads Git's sequencer state, which names the commit a rebase or a
multi-pick cherry-pick is running but leaves a standalone cherry-pick with
no usable identity (see step 9). `yonk setup` replaces an earlier driver
command with the current one.

Because Git's `rebase`, `cherry-pick`, `pull --rebase` and `stash pop` replay
changes through the same merge machinery as `git merge`, the driver runs for
all of them. That is tested end to end in
[`workflows.rs`](../crates/yonk/tests/workflows.rs) and written up in
[WORKFLOWS.md](WORKFLOWS.md), along with Jujutsu, which calls Yonk as a merge
tool instead ([jj.md](jj.md)).

The driver writes the result over ours (or to `--output`) and exits 0 when the
merge is clean and 1 when conflicts remain, which is what Git expects. Conflict
markers follow Git's `merge.conflictStyle` (`merge`, `diff3` or `zdiff3`) and
the marker size Git passes as `%L`
([`merge_cmd.rs`](../crates/yonk/src/merge_cmd.rs)).

### 1. Trivial merges

If one side did not change the file, or both sides made it identical, the
other side is taken without any parsing (`MergeStrategy::Trivial` in
[`merge.rs`](../crates/yonk-core/src/merge.rs)).

### 2. Structured drivers for lockfiles, manifests and changelogs

The benchmark found that most textual conflicts in real repositories are not
in code at all but in `package.json`, lockfiles, `go.sum` and changelogs
([`structured/mod.rs`](../crates/yonk-core/src/structured/mod.rs)). Those files,
and build manifests such as Maven's `pom.xml` and .NET `*.csproj` files, have a
structure that makes most of their conflicts mechanical, so each gets
its own merge:

| Files | Merge | Code |
| --- | --- | --- |
| `package.json`, `package-lock.json`, `npm-shrinkwrap.json` | Key by key; the same key changed to different values on both sides is a conflict, except in `package.json`: a dependency or the `version` bumped on both sides takes the higher version, and a dependency removed on one side and bumped on the other stays removed | [`json.rs`](../crates/yonk-core/src/structured/json.rs) |
| `Cargo.lock`, `uv.lock`, `poetry.lock` | Keyed `[[package]]` blocks; a dependency left pointing at a missing or ambiguous package is a conflict | [`toml_lock.rs`](../crates/yonk-core/src/structured/toml_lock.rs), [`blocks.rs`](../crates/yonk-core/src/structured/blocks.rs) |
| `pnpm-lock.yaml` (v5.4 to v9) | Key by key; each resolved package and each dependency of a project is atomic, and a dependency left pointing at a missing package is a conflict | [`pnpm_lock.rs`](../crates/yonk-core/src/structured/pnpm_lock.rs) |
| `yarn.lock` (v1 and berry) | Keyed entries, by descriptor line | [`yarn_lock.rs`](../crates/yonk-core/src/structured/yarn_lock.rs) |
| `bun.lock` (Bun's text lockfile) | Key by key; each package is atomic, `workspaces[""].version` takes the higher version as in `package-lock.json`, and a dependency left missing, pointing at another version, or a package left unused, is a conflict | [`bun_lock.rs`](../crates/yonk-core/src/structured/bun_lock.rs) |
| `go.sum` | Set of `module version hash` lines; one module version with two hashes is a conflict | [`go_sum.rs`](../crates/yonk-core/src/structured/go_sum.rs) |
| `go.mod` | Keyed directives (`require` by module path, `replace`, `exclude`, `retract`); new entries go where `go mod tidy` puts them; two different versions of one module are a conflict | [`go_mod.rs`](../crates/yonk-core/src/structured/go_mod.rs) |
| `pom.xml` (Maven), `*.csproj`, `*.fsproj`, `*.vbproj`, `Directory.Packages.props` (.NET) | Only the dependency lists: `<dependencies>` keyed by `groupId:artifactId:type:classifier`, `<ItemGroup>` of `<PackageReference>` (or `<PackageVersion>` in `Directory.Packages.props`) keyed by `Include` (case-insensitive) or `Update` plus `Condition`; entries merge as a keyed set, two versions of one artifact are a conflict, and the rest of the file is line merged | [`xml_deps.rs`](../crates/yonk-core/src/structured/xml_deps.rs) |
| `requirements*.txt`, `constraints*.txt`, `.gitignore`, `.dockerignore`, `.npmignore` | When both sides only inserted lines, both sides' lines are kept; one package pinned two ways is a conflict | [`line_set.rs`](../crates/yonk-core/src/structured/line_set.rs) |
| `.github/workflows/*.yml`, `action.yml`, `action.yaml` | Key by key (two branches adding different jobs merge clean), then GitHub Actions `uses:` pins bumped on both sides: the same action at two refs takes the higher version; a key clash is reported only where git's line merge conflicts too | [`yaml.rs`](../crates/yonk-core/src/structured/yaml.rs), [`gha_pins.rs`](../crates/yonk-core/src/structured/gha_pins.rs) |
| `docker-compose.yml`, `docker-compose.yaml`, `docker-compose.*.yml`, `docker-compose.*.yaml`, `compose.yml`, `compose.yaml`, `compose.*.yml`, `compose.*.yaml` (Docker Compose) | Key by key, so two branches adding different services merge clean; no `uses:` pin rule; a key clash is reported only where git's line merge conflicts too | [`yaml.rs`](../crates/yonk-core/src/structured/yaml.rs) |
| `*.json` (`tsconfig.json`, `.eslintrc.json`, any other JSON config) | Key by key at any depth, keeping ours' layout: entries one side removes go and entries the other adds beside them stay, and a value both sides wrote with other blanks is ours'; an array changed on both sides merges as lines; where git's line merge is clean anyway, its result is used | [`json.rs`](../crates/yonk-core/src/structured/json.rs) |
| `*.toml` (`pyproject.toml`, `Cargo.toml`, `ruff.toml`; not the lockfiles) | Tables and their keys merge key by key, keeping ours' layout and comments; an array changed on both sides merges as lines; where git's line merge is clean anyway, its result is used | [`toml.rs`](../crates/yonk-core/src/structured/toml.rs) |
| `.pre-commit-config.yaml` | `repos:` blocks keyed by `repo:` URL; a `rev:` bumped on both sides takes the higher tag, or conflicts when that is unclear | [`precommit.rs`](../crates/yonk-core/src/structured/precommit.rs) |
| `CHANGELOG`, `CHANGES`, `HISTORY`, `NEWS` (`.md`, `.rst`, `.txt`) | Entries both sides added at the same place are both kept, ours first unless the repo's past merges put theirs first | [`changelog.rs`](../crates/yonk-core/src/structured/changelog.rs) |
| `*.md`, `*.markdown`, `*.mdx` (other than changelogs) | Section by section, matched by heading path; only tried when the line merge conflicts, and any section it cannot vouch for leaves git's conflicts | [`markdown.rs`](../crates/yonk-core/src/structured/markdown.rs) |

Each driver answers `Clean`, `Conflict` or `Unsupported`. `Unsupported` (a
parse error, duplicate keys, a layout it cannot reproduce byte for byte), or a
version over 8 times the size limit, means Yonk carries on as if the file had
no structured driver, which for these files ends in the line merge. A structural
`Conflict` is never turned into a clean merge: Yonk writes the line merge's
conflicts, or one whole-file conflict when the line merge would have been
clean ([`merge_report`](../crates/yonk-core/src/structured/mod.rs)). In
`package.json` that conflict is narrower when the only clashes are arrays both
sides changed in ways that can't be combined (two edits to one element, say):
each such array gets its own markers, and the rest of the file is merged key by
key. Any other clash still marks the whole file.

#### Versions bumped on both sides: `merge.yonk.bumps`

When both sides bumped the same value to two different, strictly higher
versions (a dependency in `package.json`, the project version in
`package-lock.json`, a package in `Cargo.lock`, `uv.lock` or `poetry.lock`, a
`==` pin in a requirements file, a `rev:` in `.pre-commit-config.yaml`, an
action's pin in a GitHub Actions workflow), Yonk
takes the higher one by default
([`bump.rs`](../crates/yonk-core/src/structured/bump.rs)). That is a policy,
not a fact, so the driver says so on stderr, one line per bump:

```text
yonk: package.json: took higher dependencies.express (^4.18.2 vs ^4.21.0)
```

and records it in the merge's provenance, where `yonk explain` lists it as a
`bump` entry. To keep these as conflicts instead:

```bash
git config merge.yonk.bumps conflict   # default: higher
```

Downgrades, mixed operators (`^` against `~`; an exact pin against a `^`/`~`
range is taken only in `package.json` dependencies), and values that do not
parse as versions are always conflicts, whatever the setting.

#### Whose new changelog entries go first: `merge.yonk.changelogOrder`

Where both sides added changelog entries at the same place, the three
versions can't say whose go first, and repos differ (click and express put
ours first; typeorm picks either, about half and half). When the order would change the result,
the driver reads the last 20 merges of the same file reachable from `HEAD`,
replays each one's changelog merge both ways and counts which order the
person wrote; theirs first only wins with strictly more votes
([`changelog_order.rs`](../crates/yonk/src/changelog_order.rs)). The answer
is cached in the git dir, and a theirs-first choice is noted on stderr. To
fix the order instead:

```bash
git config merge.yonk.changelogOrder theirs   # ours, theirs, or learn (default)
```

### 3. Parse each version once

The language comes from the path: an exact file name first, then the extension
([`Language::from_path`](../crates/yonk-core/src/language.rs)). Built-in
language packs cover TypeScript (`.ts`, `.mts`, `.cts`, `.tsx`), JavaScript
(`.js`, `.jsx`, `.mjs`, `.cjs`), Python (`.py`, `.pyi`), Go, Rust and Java
([`parse/`](../crates/yonk-core/src/parse/mod.rs),
[LANGUAGE_PACKS.md](LANGUAGE_PACKS.md)).

Base, ours and theirs are each parsed once with tree-sitter into an ordered
list of entities: functions, classes, methods, types, constants, import blocks,
and interstitial spans for everything in between. The spans tile the file
exactly, so concatenating them gives back the original bytes. Any syntax error
or missing node in any of the three versions stops the entity merge
([`parse_entities`](../crates/yonk-core/src/parse/mod.rs)).

The interstitial spans are then folded into the named entities around them:
blank lines and lone closing braces go with the entity after them, top-level
statements and loose comments with the entity before them. Code after a
class's last member becomes a unit of its own, so members both sides add at
the end of a class land inside it (`units` in
[`merge.rs`](../crates/yonk-core/src/merge.rs)). A stand-alone section
comment between two top-level definitions (`// ---- fixtures`, with blank
lines around it) is a unit of its own, so functions both sides add right
before it or right after it don't each carry it. That holds only while every
version keeps base's section comments in place; when a side edits, deletes or
moves one, it folds into the unit before it as usual
([`merge/comments.rs`](../crates/yonk-core/src/merge/comments.rs)).

Comments before the first import or definition are part of the file header,
one unit that merges by lines. When one side drops such a leading comment
(deletes or edits it) and the other moves it within the header, that merge
could bring the comment back without a conflict. So Yonk gives the whole file
to the line merge (`Ambiguous` below), which usually conflicts there
(`moved_in_header` in
[`merge/comments.rs`](../crates/yonk-core/src/merge/comments.rs)). If only one
side touched the header, or the other side changed a different comment, this
rule does not apply.

Top-level calls that repeat (`app.use(logger)`, `app.use(router)`, or one
route registered twice) are units too, keyed by order within their callee
group (`app.use(…)#1`, `#2`), so an edit to one of them merges past a delete
or rename of the function before it. Pairing by order is only trusted while
every version has the same number of calls in the group and none moved; any
other group folds into the unit before it as usual
([`merge/groups.rs`](../crates/yonk-core/src/merge/groups.rs)).

### 4. Match entities across base, ours and theirs

[`matching.rs`](../crates/yonk-core/src/matching.rs) pairs the units of the
three versions:

1. by key, `(kind, name)`;
2. leftover entities by body similarity (80% by default, ignoring the old
   name), which detects renames; a Rust `impl` whose lifetime one side renamed
   (`impl<'a> Source<'a>`) pairs with itself, its members too;
3. entities added on both sides under the same key are paired with each other;
4. an entity whose text is unchanged but whose position moved is a move.

For each side, every unit is then unchanged, modified, added, deleted, moved
or renamed relative to base.

```mermaid
flowchart LR
    subgraph base
      b1["fn login"]
      b2["fn logout"]
      b3["fn refresh"]
    end
    subgraph ours
      o1["fn login (edited)"]
      o2["fn logout"]
      o3["fn refresh"]
    end
    subgraph theirs
      t1["fn login"]
      t2["fn signOut (renamed)"]
      t3["fn refresh"]
      t4["fn audit (added)"]
    end
    b1 --- o1
    b1 --- t1
    b2 --- o2
    b2 -. similar body .- t2
    b3 --- o3
    b3 --- t3
```

### 5. Shortcut: nothing structural changed

If no unit was added, deleted, moved or renamed on either side and Git's line
merge is clean, Yonk returns Git's line merge byte for byte
(`MergeStrategy::GitIdentical`). On those inputs the output is exactly what
`git merge` produces.

### 6. Merge entity by entity

For each matched unit ([`merge.rs`](../crates/yonk-core/src/merge.rs)):

| Ours | Theirs | Result |
| --- | --- | --- |
| changed | unchanged | take ours |
| unchanged | changed | take theirs |
| same change | same change | take it once |
| changed | changed differently | line-level 3-way merge inside that entity only; any conflict is scoped to it |
| added | added with the same name, different text | conflict |
| deleted | changed, moved, renamed or wrapped | conflict |

A top-level call has no name, so what it calls tells whether the other side kept
it: `stop(1)` deleted by one side, and moved and edited to `stop(2)` by the
other, is a conflict when nothing else at the top level calls `stop`. A
JavaScript, TypeScript or Python call whose first argument is a plain string is
known by that string too: `describe('y', ...)` is another call than
`describe('x', ...)`.

The file is then assembled in ours' layout, or in theirs' layout when only
theirs moved units, so a move is kept whichever side made it. Units only one
side added follow their nearest anchor; where both sides added after the same
anchor, ours' come first.

The line merge used inside an entity (and for every fallback) is a pure-Rust
port of Git's xdiff merge, with the histogram diff `git merge` uses, so its
output matches Git's on the same inputs
([`line.rs`](../crates/yonk-core/src/line.rs)).

When both sides rewrote one TypeScript, JavaScript or Python import block, each
in its own way (one sorted it and the other added names), the block merges as a
set of names: ours' block, without the names theirs removed and with the names
theirs added, in the statement for their module. `type`, default, namespace and
`as` are part of a name. It stays a conflict when a comment or an import
without names (`import "./x"`) is in the conflicting lines, when a name would be
bound to two things, when a name now comes from another module, and when one
side removed a name that the other side's new code uses. A comment behind an
import on the same line ends the block for Yonk, so such blocks usually stay
conflicts too (`as_sets` in
[`merge/import_edits.rs`](../crates/yonk-core/src/merge/import_edits.rs)).

Where Git conflicts in an import block of these languages or Go, Yonk keeps the
conflict too when one side changed what an imported name stands for and the
other side's new code uses that name. The same goes for a name that one side
started to import while the other side's new code reads it without importing
it, such as the builtin `open`. Code that a side only wrapped or joined is not
new: its tokens and the syntax around them are the same
([`imports/layout.rs`](../crates/yonk-core/src/imports/layout.rs)).

### 7. Validate before writing

A clean entity merge is not trusted until it passes three checks
([`merge.rs`](../crates/yonk-core/src/merge.rs)):

- the merged file parses again without errors;
- every line between entities (top-level statements, loose comments, closing
  braces) appears as often as a 3-way merge allows: never carried twice, never
  lost (`loose_lines_conserved`);
- every definition that sat inside a block (an `if`, a `try`, a class) is still
  inside that block under its name (`blocks_kept`).

If any check fails, Yonk throws its result away and uses the line merge.

Where Git conflicts in the file, a clean result is also searched for an import
that one side added (TypeScript, JavaScript, Python, Go) of a name that the
other side's new code reads without importing it, such as the builtin `open`.
That import becomes a conflict
([`imports/captured.rs`](../crates/yonk-core/src/imports/captured.rs)).

A result that passes is then compared with Git's own merge of the whole file
(`git merge-file`'s, or the histogram merge `git merge` runs). **Where Git's
merge is clean, the answer is Git's text or a conflict, never a third text:**
when both are clean and the texts differ, Yonk returns Git's. The merge is
reported as `git-identical` with `git_text_taken` in `yonk merge --json`, and
`yonk stats` counts it. The line merge runs once per file; `yonk stats` needs
its result anyway.

Git's text is not taken when a check finds it broken: the tests of step 8, a
result that doesn't parse, a definition outside the block or class it belongs
to, a definition, statement or import that both sides added and Git now has
twice, or a name that lost
its import. Then Yonk's text stands if the same checks find nothing in it, and
the whole file is a conflict if they do.

Where Git conflicts and Yonk is clean, Yonk counts each line in the three
versions and in its result, and takes Git's conflict if a line that a side
deleted is back, or a line stands more or less often than both sides' edits
allow ([`merge/lines_kept.rs`](../crates/yonk-core/src/merge/lines_kept.rs)).
It can't see a line in the wrong place, a line that one side added and that is
missing, or code that one side changed or renamed and the other deleted.

Two small differences from Git stay:

- Yonk drops blank lines that Git leaves where a side deleted a definition;
- Yonk drops the comma that Git leaves after the last member of a JSON object,
  which makes the file invalid.

The structured formats of step 2 follow the same rule, with their own checks (a
key or package twice, a TOML key in the wrong table). Lockfiles and `go.sum`
don't: a clean line merge is known to be wrong for them, so they keep their own
merge ([`structured/mod.rs`](../crates/yonk-core/src/structured/mod.rs) gives
the reason for each).

Where Git conflicts and a structured merge is clean, its lines are counted as for
code, in lockfiles too, and Git's conflict is used if the count is wrong
([`structured/line_counts.rs`](../crates/yonk-core/src/structured/line_counts.rs)).
A comma at the end of a line doesn't count. Changelogs are not checked: a release
moves entries that the other side may have deleted.

### 8. Never worse than git

Step 7 covers a clean entity merge; this step covers one with conflicts. When the entity merge leaves conflicts but Git's line merge of the whole file
is clean (either `git merge-file`'s Myers merge or the histogram merge `git
merge` runs), Yonk returns Git's clean result. Yonk never conflicts where Git
would not, with one exception: Git's clean result is a false clean merge that
the entity merge caught. That is when

- a semantic check finds a reference to a symbol one side renamed or deleted,
  or a definition added twice, in Git's result (`breaks`);
- one side deleted a definition whose code the other side edited;
- both sides edited one definition and the line merge of that definition alone
  conflicts (Git only lined the edits up differently in the whole file);
- one side moved a definition that the other side deleted, or into a block
  the other side deleted;
- Git's result doesn't parse though all three versions do (one side unwraps a
  block, the other moves its closer).

Then the entity conflict stands (`entity_caught` and `git_clean` in
[`merge.rs`](../crates/yonk-core/src/merge.rs)). A result of Git's that doesn't
parse is refused on every other path too, such as after step 7 rejected the
entity merge (`refuse_unparsed`); there the lines that differ conflict as one block.

Where stand-alone comments look alike (the same first line), Myers can pair
them wrongly, so a clean `git merge-file` result is replaced by `git merge`'s
histogram result, or refused if histogram conflicts (`agreed_clean`). A clean
result is also refused when it puts something in the wrong place (`misplaced`
in [`merge/comments.rs`](../crates/yonk-core/src/merge/comments.rs)). The
file's opening comment starts with the same line on both sides whenever both
edit further down, so it is left out of that check when the result is certain:
there is one way to pair each side's lines with base's, the two sides made the
same edit or have an unchanged line between theirs, the result has all of both,
and the opening comment can't be mistaken for
another: none of its lines (bare comment markers and rules aside) occurs
anywhere else in any version or in the result.

On the [2026-12-12 benchmark](BENCHMARK.md#2026-12-12-five-repos-after-never-worse-than-git-bead-yonk-9h9)
of 1,500 real merges in five repositories, Yonk added no conflict that Git did
not have.

```mermaid
flowchart TD
    EC["Entity merge has conflicts"] --> GC{"git's line merge clean?"}
    GC -- no --> KEEP["Keep Yonk's conflicts<br/>(scoped to entities)"]
    GC -- yes --> FC{"False clean merge?<br/>dangling reference, delete vs edit,<br/>both edited one definition,<br/>move vs delete"}
    FC -- yes --> KEEP
    FC -- no --> TAKE["Use git's clean result"]
```

### 9. Semantic checks across files

Git calls a merge driver once per file, so `yonk merge` never sees the other
files of a merge: a rename in one file plus a new caller of the old name in
another file merges cleanly file by file and still breaks the build.
[`yonk check`](../crates/yonk/src/check.rs) runs after the merge (or on a pull
request, with `--base` and `--head`, which the GitHub Action in
[`action/`](../action/action.yml) does) and runs
[`checks::check_merge`](../crates/yonk-core/src/checks/mod.rs) over every file
either side changed. It reports:

- **broken references**: one side renamed or deleted a symbol, or the import
  that bound it, and the merged code still uses it;
- **duplicate definitions**: both sides added a definition with the same name
  and different bodies, and the merged file keeps both (across files only for
  Go, where a directory is one package);
- **both-edited definitions**: both sides edited one function differently,
  or added different versions of it and the merge kept one.
  The merge may be clean, but nobody has seen the combined code. This is a
  review hint, reported as a failure only with `--strict`. So is a member
  (`x.old`) that one side renamed on every use in a file while the other added
  a use of the old name: its type is often out of sight, and the old name may
  still work.

The checks compare tree-sitter identifiers by name. They are a heuristic, not
a type checker: uses through strings or reflection are invisible, and a name
reused elsewhere can produce a false alarm
([`checks/mod.rs`](../crates/yonk-core/src/checks/mod.rs)). Inside the merge
driver, the same checks only decide whether to keep an entity conflict over
Git's clean result (step 8). The exceptions include two rules for which the
driver reads other files of the merge from Git: the npm dependency break and
the deleted-method rule.

**The npm dependency break at merge time** (bead yonk-jmjg): a clean merge
of a JavaScript or TypeScript file that keeps a side's new import of a
package the merged `package.json` no longer declares — the other side
removed it — puts the import's lines in a conflict and says so on stderr
([`npm_deps.rs`](../crates/yonk-core/src/checks/npm_deps.rs)). Git hands
the driver one file at a time, so the `package.json` files are read from
the merge base, `HEAD` and the merged head for `git merge`. For a
cherry-pick or rebase, Yonk uses the picked commit's only parent as
base, the pre-merge index (`:0:path`) as ours and the picked commit as
theirs. This includes staged removals with `git cherry-pick -n`.
The optional `--theirs-label=%Y` identifies the picked commit.
Without an expanded label the driver reads Git's
sequencer state (`rebase-merge/done`, `sequencer/todo`), which a rebase or
a multi-pick cherry-pick keeps but a standalone cherry-pick does not —
that pick is not checked, as it never was. When the merge is known but
its `package.json` files cannot be read (a label naming no commit here, a
root or merge commit picked, a git failure), the driver keeps Git's line
merge with a warning rather than trust a clean merge it could not check
([`merge_cmd.rs`](../crates/yonk/src/merge_cmd.rs)).

**The deleted-method rule** (beads yonk-zerh0 and yonk-3ud2r): when one side
adds a call to a method that the other side deleted in another file, and
nothing the call could mean still defines it, the driver keeps Git's conflict
in the calling file. It applies only where the entity merge is clean and Git's
line merge conflicts, in a `git merge` of one commit, a cherry-pick or a
rebase. A pick is identified as above; unlike the npm check, it keeps the
merge as it is when it cannot read what it needs. New C# code that uses the
old name of a type the other side renamed keeps Git's conflict in the same
way. The exact conditions are in
[ARCHITECTURE.md](ARCHITECTURE.md)
([`crossfile_conflicts.rs`](../crates/yonk-core/src/checks/crossfile_conflicts.rs)).

## When Yonk falls back to git

A fallback means Yonk writes the same line-level merge Git would, so the result
is never worse than Git's. Each fallback is recorded as a `FallbackReason` in
[`merge.rs`](../crates/yonk-core/src/merge.rs). The merge driver writes it
to the local stats file `.git/yonk/stats.jsonl` as `strategy`
(`line:unsupported-language`, `line:ambiguous` and so on, see
`strategy_name` in [`stats.rs`](../crates/yonk-core/src/stats.rs)), which
`yonk stats` reads:

| Reason | When |
| --- | --- |
| `UnsupportedLanguage` | The path has no entity parser (and no structured driver that understood it): Markdown, YAML, TOML, a `package.json` the JSON driver could not handle, and so on. |
| `TooLarge` | A version is over `MergeOptions::max_file_bytes` (1 MiB by default). |
| `ParseError` | A version has a syntax error or a missing node, or the entity spans do not index the source. |
| `ParseCancelled` | A version's parse ran over its work or time budget and was cancelled (tree-sitter's error recovery can blow up on garbage input; a big file on a loaded machine can hit the time budget). Reported apart from `ParseError` because the file may be valid. |
| `Ambiguous` | Entity identity is unclear: duplicate names (overloads, repeated top-level calls) that moved, a class member that would land outside its class, one side wrapped code in a block or moved it while the other deleted it and Git's line merge conflicts there too, one side deleted a unit that the other swapped with a neighbour, or one side dropped a leading comment that the other moved within the file header. The same merge with the two sides swapped was tried too, and it was unclear or not clean either. |
| `InvalidResult` | The entity merge was clean but failed validation (step 7): the result does not parse, a statement between entities was lost or doubled, or a definition left its block. |
| `EntityConflict` | The entity merge conflicted but Git's line merge was clean and not a false clean merge Yonk caught (step 8), so Git's result was used. |
| `CrossFileConflict` | Yonk merged the file cleanly, but new code uses an entity that conflicts in another file of the same merge, so Yonk kept Git's line conflict. |
| `LinesNotKept` | The entity merge, or that of a structured driver, was clean where Git conflicts, but a line was back, doubled or lost (step 7), so Git's conflict was used. |

Two more ways a file ends up merged line by line, without a `FallbackReason`:

- a structured driver answered `Unsupported` (step 2), and the file then has no
  entity parser either: reported as `UnsupportedLanguage`;
- the file is not routed to Yonk in `.gitattributes`, so Git merges it itself.

### Breaks caught and refused clean merges

When Git's line merge is clean but Yonk keeps a conflict (step 8), the stats
file says why, so `yonk stats` and the `--card` tile "semantic breaks caught"
only claim what a check can show:

- `breaks` (summed as `breaks_caught`): findings in Git's clean result that
  show it is wrong. That is a semantic check finding (a dangling reference, a
  clashing definition) or a top-level literal both sides added one key to with
  different entries, which Git's result holds twice (a silent override in
  JS/TS and Python). A duplicated key is a clashing
  definition inside a literal, so it counts like one.
- `refused_clean` (summed as `clean_merges_refused`, printed as
  `refused clean`): Yonk kept the conflict on structure alone, with no finding.
  That covers an edit to a definition the other side deleted or moved, a keyed
  statement both sides added differently, and overlapping edits that Git's
  whole-file merge lined up differently. Git's result there hides a conflict,
  but nothing shows that it breaks the code, so these are not counted as
  breaks caught.

A merge is one or the other, never both. `yonk bench` follows the same line:
its "caught breaks" use `breaks`, and a refused clean merge stays in "added by
Yonk", so the benchmark never overstates what Yonk caught (bead yonk-k4fz).

And one case where Yonk does not merge at all: a version that is not valid
UTF-8 text. `yonk merge` then exits with status 2 without writing anything
([`merge_cmd.rs`](../crates/yonk/src/merge_cmd.rs), [`lib.rs`](../crates/yonk/src/lib.rs)),
and Git treats a failing driver as a conflict, so the file is left as ours
for a person to resolve. Never a clean merge.

The rule behind all of these is in [CONTRIBUTING.md](../CONTRIBUTING.md#the-one-rule-that-matters-most-fallback-is-sacred):
any error in the entity merge falls back to the line merge, never to a crash
and never to a wrong clean merge.

## After the merge: a conflict that branch history settles

The merge driver sees three texts and no history. `yonk resolve <path>`, given
no fix, looks at the history of a plain `git merge`
([`later_side`](../crates/yonk/src/absorbed.rs)). When one branch's own commits
once held the other side's exact file and then changed it, that branch's file is
the newer one, and it is kept. The report's `reason` names the commit.

Two branches can write the same small edit by chance, so one of these must hold
too: the file is not in the merge base; every file git leaves in conflict
matches the same way; a new file matches at that same commit; or it is the only
file in conflict and the newer one still has every word the other side added, at
least three of them long. When only the conflicts of a file match, and not the
whole file, they alone are taken from that branch.

It stays a conflict when the branch went back to a version from before it held
the other side's file, when the match is only the merge base's version, when the
checks of step 7 refuse the result, or when history is missing. The command never
fetches any.

## Answers to common objections

**Why not just use Git's line merge?** Git conflicts whenever two edits touch
or overlap in the line diff, even when they are in different functions (two
agents each appending a function at the end of one file). Yonk merges those by
entity. Where Git is already clean, Yonk returns Git's result unless it caught
a false clean merge (step 8).

**Does it work with rebase?** Yes. Rebase, cherry-pick, `pull --rebase` and
`stash pop` all go through Git's merge machinery and call the driver; see
[WORKFLOWS.md](WORKFLOWS.md).

**What about false clean merges, the worst outcome?** Yonk turns deletes
against changes into conflicts, validates every clean entity merge before
writing it (step 7), and keeps an entity conflict where Git's clean result is
broken (step 8). These rules are hunted by property tests
([`property.rs`](../crates/yonk-core/tests/property.rs)), fuzzing
([`fuzz/`](../fuzz/README.md)) and a fixture corpus
([`fixtures.rs`](../crates/yonk-core/tests/fixtures.rs),
[`scenario_matrix.rs`](../crates/yonk-core/tests/scenario_matrix.rs)). They are
not a proof: the benchmark records the false clean merges found so far, such as
a rename on one side and new calls to the old name on the other, in
[BENCHMARK.md](BENCHMARK.md#2026-12-12-five-repos-after-never-worse-than-git-bead-yonk-9h9).
Run `yonk check` after a merge to catch that class of break across files.
