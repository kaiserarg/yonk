# Architecture

## Merge pipeline (`yonk merge --marker-size %L %O %A %B %P --theirs-label=%Y`)

Git calls the driver with three temp files (base, ours, theirs) and the real
path. The driver writes the result into "ours" and exits 0 when clean, non-zero
when conflicts remain. Conflicts use git's `merge.conflictStyle` (merge, diff3
or zdiff3, read from `git config` only when a conflict is written) and the
marker size `%L`, in every path: whole-file line merge, line merge inside an
entity, and conflicts between whole entities.

1. **Detect language** from the path (`yonk_core::Language`). Unsupported, or
   larger than `MergeOptions::max_file_bytes` -> line merge.
2. **Parse** each version once with tree-sitter into an ordered list of
   entities (`parse` module). Entities tile the file exactly: functions,
   classes, methods, types, constants, import blocks, top-level statements
   with a stable key (`exports.version = ...`, `describe('x', ...)`), and
   `Interstitial` spans for everything between. A syntax error -> line merge.
3. **Match** entities across base / ours / theirs by `(kind, name)`, with body
   similarity to detect renames and moves (`matching` module).
4. **Merge** entity by entity (`merge` module):
   - changed on one side only -> take that side;
   - changed identically on both -> take it;
   - changed differently on both -> line-level 3-way merge inside the entity
     (`line` module), conflicts scoped to that entity;
   - added on both with the same name and different bodies, or deleted on one
     side and modified on the other -> conflict.
5. **Assemble** the file in "ours" order, placing theirs-only additions after
   their nearest anchor.
6. **Check** (`checks` module): flag references to symbols renamed or deleted
   on the other side, duplicate definitions, and both-sides edits to one
   function. The merge driver does not run these; `yonk check` runs them after
   a merge (or, with `--base`/`--head`, on a PR) and exits 2 on a broken
   reference or duplicate definition. `yonk check --strict` also exits 2 on a
   function both sides edited, and on a new use of a member that the other side
   renamed all over the file (`checks/renamed_member.rs`). Findings never
   change the merged file. The merge check hooks (below) run `yonk check` on
   every merge before it is committed.

Invariant: any failure in steps 2 to 5 falls back to the line merge. A wrong
"clean" merge is the worst possible outcome; a conflict is always acceptable.

The same pipeline explained for readers, with diagrams and the full list of
fallback reasons: [`HOW_IT_WORKS.md`](HOW_IT_WORKS.md).

### Cross-file references

The driver sees one file at a time, so it cannot know that code it keeps uses
a definition that lives in another file. It does not conflict on that
suspicion: the shape it would have to conflict on (each side adds a new
function next to the other's) is exactly the merge Yonk exists to resolve,
and in the cases seen so far the break was not even in the merge but in the
resolution of another file. Example (`tests/fixtures/go_crossfile_dropped_field`,
prometheus f6beddd492fd): both sides append a test to `features_test.go`, so
git conflicts and Yonk keeps both; ours' test reads a struct field ours added
in `parse.go`. Git's and Yonk's merge of `parse.go` keep the field, but the
person resolving the conflict in `main.go` took theirs and deleted the field,
and the kept test no longer compiles.

The rule: cross-file references are checked over the whole merge, after
resolution and before commit, by `checks::check_merge` (the base, ours,
theirs and final merged text of every changed file), which `yonk check`
runs, by default from git hooks before every merge commit (next section). A use in the merged code is a broken reference when its name is defined by
some input version (an entity, or a Go struct field or interface method) and
by no merged file, and the merged file uses it more often than every input
version that lacks the definition. That covers a symbol one side deleted
while the other side added a use, and a definition a side added that the
resolution dropped while keeping its uses. Names are compared without types,
so these are warnings, as for the other checks.

The plainest case is a rename against a new caller in another file (bead
yonk-0rbx, found by `yonk bench`): one side renames `setPrototyeOf` in
`lib.js` and updates its caller in `app.js`; the other side adds a new call
to the old name in `app.js`. Git conflicts on `app.js`; the driver, seeing
only `app.js`, merges it cleanly, which is right for that file. The
`pre-merge-commit` hook then flags `app.js: setPrototyeOf` as a broken
reference and stops the commit (`crates/yonk/tests/merge_check_hooks.rs`;
JS, TS, Python and Go in `crates/yonk-core/tests/crossfile_rename.rs`). For a C# type it takes proof that the name is
gone, as names there come from files nobody imports (`checks/renamed_type_csharp.rs`).

The limit: this protection lives in the hooks and in `yonk check`, not in
the driver. A merge made without them is not checked before it lands:
`--no-verify`, a repository where `yonk setup --no-merge-check` was used or
the hooks were never installed, or merges made outside a local checkout (a
forge's merge button, `git merge-tree` in a script). For those, run `yonk check` (on the
merge commit, or `--base`/`--head` on a pull request, as the GitHub Action
does); `post-merge` reports such a merge when it later arrives by
fast-forward, but cannot undo it. A rebase (`git rebase`, `git pull
--rebase`) replays each commit through the driver and commits it without
running the merge hooks, so the same rename can reach a rebased branch;
`post-rewrite` reports it after the rebase (bead yonk-o1mg), but cannot stop
it. `git cherry-pick` (bead yonk-1h13) is checked as the merge it makes (base:
the picked commit's parent, ours: `HEAD`, theirs: the picked commit): a pick
finished after conflicts runs `pre-commit`, which stops it; a clean pick runs
only `post-commit`, which reports it. A pick made with `--no-commit`, or
finished after conflicts with `--no-verify` and without `-x`, is not checked:
nothing left names the picked commit.

### Cross-file conflict links (bead yonk-slg.60)

One exception, inside the driver: a file whose new code uses an entity that
another file of the same merge leaves in conflict. In the real prometheus
f6beddd492fd merge both sides append a test to `features_test.go` that calls
`setFeatureListOptions`, and `main.go` conflicts inside that function (ours
adds a feature case the new test checks, theirs turns it into a no-op). Git
conflicts the test file; a clean entity merge there hid that the test
depends on how `main.go` gets resolved, and the human resolving it dropped
ours' test.

The rule (`checks::crossfile_conflicts`, run by `yonk merge` during a git
merge only, keyed by `HEAD` and git's `GITHEAD_<commit>` variables): each
driver run records the entities it leaves in conflict in
`.git/yonk/merge-run`. A file that merges cleanly, where a side's added lines
name an entity (its last name segment) in conflict in another file of the
merge, keeps git's own line-merge conflict when git conflicts it (reported
as the line fallback `FallbackReason::CrossFileConflict`,
`cross-file-conflict` in `--json` and `line:cross-file-conflict` in the merge
stats, with `kept git's conflict` on stderr), and is
reported on stderr when git's merge is clean too. Yonk never adds a conflict
git would not write, and never keeps a clean merge git would not make while
the code it uses is in conflict. git merges paths in reverse order, so a file
can be merged before the conflict it depends on (`foo_test.go` before
`foo.go`); its result is final by then, so files Yonk merged cleanly where git
conflicts are recorded too, and the later conflict names them on stderr
instead. Any error reading or writing the record leaves the merge as it is.
The record is written on any git merge where Yonk merges a file cleanly that
git conflicts, opted in or not, and is replaced by the next merge (its key
also holds the git process id on Linux, and elsewhere the time git made
the `index.lock` it holds through the run, so a merge re-run after `--abort`
starts fresh: the re-run's first driver run of any file replaces a record of
another run, so `yonk conflicts` never lists the aborted run's links). Rebase, cherry-pick, `am` and `stash` set no `GITHEAD_`
variable, so the rule does not run there. A file that falls back to the line
merge has no per-entity decisions, so it records the entities its conflict
blocks fall in as its conflict packet attributes them (bead yonk-h25e); if a
version does not parse, the blocks are named from the versions that do (bead
yonk-lyo6), and only a file none of whose versions parses names none. The
record also keeps every link it finds
(`link` lines: the linked file, the conflicted file and entity, and whether
the linked file kept git's conflict or merged cleanly), and `yonk conflicts`
lists each linked file next to the conflict it depends on (text listing,
`yonk conflicts <path>` and the `linked` field of `--json`), but only while
the record's key names the current `HEAD` and `MERGE_HEAD` (bead yonk-0hko).
`yonk check` flags a resolution that drops what a linked file relies on
(bead yonk-slg.61).

A second rule needs no conflict elsewhere (bead yonk-zerh0): git's conflict
stays when one side adds a call to a method the other side deleted in another
file. In vscode 613fe2ad5a63 (`agentService.ts`) git conflicts the calling
file, and a clean entity merge there called a method that was gone. The rule
applies when all of these hold (`uses_of_gone_code` in `merge_cmd.rs`):

- git is merging one known commit (`merge_context`): a `git merge` of one
  commit (exactly one `GITHEAD_<commit>`, so not an octopus merge), or a
  commit that a rebase or cherry-pick applies (bead yonk-3ud2r). That commit
  comes from git's label for the other side (`--theirs-label=%Y`, git 2.44 or
  newer) or, without a label, from the state git keeps during a rebase or a
  cherry-pick of several commits. The default driver passes the label, so a
  cherry-pick of a single commit is covered from git 2.44. A picked merge commit,
  `am`, `revert` and `stash` never are.
- The file is code Yonk parses, its entity merge is clean, and git's own line
  merge conflicts it. Where git merges clean too, `yonk merge` says nothing.
- A side's added lines call the name as a method (`added_calls`: `.name(`,
  `.name?.(`, `.name<T>(`, `.name::<T>(`), outside strings and `//` comments,
  and the merged text keeps the call.
- The other side removed a method of that name from another file, or deleted
  that file (`calls_to_deleted_methods`). A deleted top-level function does
  not count.
- Nothing the call could mean still defines the name. In the files either side
  changed, any definition of that name counts. In an unchanged file, only one
  the calling file or the file that lost the method could reach counts
  (`defines_for`): a method whose class or other owner either of them names,
  or a top-level definition in a module either of them names. So an unrelated
  class with a method of the same name does not hide the deletion.

It reads the other files from git, not from the work tree or
`.git/yonk/merge-run`, so the order git merges files in does not matter. In a
`git merge` the three versions are the merge base, `HEAD` and the merged
commit; in a rebase or cherry-pick they are the picked commit's parent, the
index and the picked commit (`merge_revs`). It reads the files of the caller's
language (TypeScript, TSX and JavaScript count as one) that either side changed
from the base, merged in memory where both did, then the unchanged files of
the base that contain the name (`git grep`). The cheap tests come first, so
most merges read no other file, and a file is merged only when it mentions a
name that one of them is known to have lost as a method (`deleted_methods`):
in a wide merge hundreds of files may call a library's `Assert.Equal`.

The kept conflict is reported like a link (`cross-file-conflict`), and stderr
names the method, the side that deleted it and the file: ``kept git's
conflict: its new code calls `unregister`, which ours deleted in
registry.ts``. It is not recorded in `merge-run`, so `yonk conflicts` lists no
link for it. The lookup is by name, not by type. Any error, or a file that
mentions the name but can't be read or parsed, leaves the merge as it is.

The same lookup finds new C# code that uses the old name of a type the other
side renamed (`checks::use_of_renamed_type`). In dotnet/efcore b6afc5172726 one
side renamed `TestEnvironment` and the other added a test that reads it; git
conflicts the test file. What counts as renamed and as a use is the rule of
`yonk check` (`checks/renamed_type_csharp.rs`). The driver doesn't know how the
merge's other files end: one that conflicts counts as the side that renamed the
type has it. With `--output` it needs the merge git is in, like the rule above;
where that can't be read, `yonk merge` merges the file clean and `--json` lists
`renamed-type` in `checks_not_run`.

### Rival tests (beads yonk-qj2l, yonk-4olq)

Two sides can add tests that expect opposite behaviour of the same code. In
express dde1f7d6e8d8, `test/res.clearCookie.js`, one side tests that
`clearCookie` honours `expires` and `maxAge`, the other that it ignores them
(`tests/fixtures/js_describe_rival_case_adds_conflict`). Keeping both is a
false clean merge.

The driver catches this from the test file alone (`rival_adds` in
`parse/ecma.rs`, JavaScript and TypeScript). When both sides add cases at one
place in one suite, and their titles share a word that the suite's path and
its base cases don't use, those cases and their neighbours added at that
place conflict. The rest of the file merges as usual. If the merge can't pin
the cases down, the line merge decides.

`RunLog::rival_tests` (`checks::crossfile_conflicts`, JavaScript, TypeScript
and TSX) uses cross-file context instead of titles. It pairs an `it(` or
`test(` case from each side, in a `describe`, `context` or `suite` block of
the same title, when the added lines of both name an entity (its last name
segment) in conflict in another file of the merge. It covers changed tests as
well as added ones, and skips a pair whose title and added lines are the same.
It returns the first pair: both tests, the block, the entity and its file.

No command calls it yet, so the driver's protection today is the title rule
and the cross-file link rule above. The check is a text scan that never
changes a merge result, and it sees only conflicts already recorded: git
merges paths in reverse order, so the code under test can conflict after its
test file has merged.

### Refactor replay (`yonk refactor`, `Yonk-Refactor:` trailers)

`yonk refactor rename|signature` (CLI and MCP tool `refactor`) rewrites a
top-level function's definition and every caller in one call
(`yonk_core::refactor`: syntactic, per language family, all or nothing; a
file that also binds the name to something else refuses the refactor) and
records the operation as a `Yonk-Refactor: {json}` commit trailer.

During `git merge`, the driver looks up the trailers each side added since
the merge base (with git, only for files both sides changed, the only ones git hands the driver)
and replays the other side's operations onto this side's version and the
base before the entity merge (`refactor::replay`): `base' =
ours_ops(theirs_ops(base))`, `ours' = theirs_ops(ours)`, `theirs' =
ours_ops(theirs)`. New callers of a renamed or re-signatured function come
out rewritten, and a rename against a body edit merges cleanly instead of
conflicting. The trailer also names the modules that re-exported the
function under its name when it was planned (`"via"`: TS barrels, Python
`__init__.py`, Rust `pub use`), so replay, which sees one file at a time,
rewrites new callers that import through one of them too; a trailer
without `via` only reaches direct importers. Any refusal (both sides refactored the same function, a
shadowed or colliding name, a file that doesn't parse) merges the original
texts, so replay can only turn a broken reference into a fixed one. Rebase,
cherry-pick and forge merges don't replay yet; `yonk check` still flags
those. `YONK_REPLAY=0` turns replay off. The merge base and whether either
side recorded an operation are looked up once per git run, by the first
driver call that needs them, and kept in `yonk-merge-facts` in the work
tree's git dir (`merge_cmd::run_facts`). The file is keyed by HEAD, every
`GITHEAD_<commit>` and git's process id (or its index lock's time); any
mismatch or malformed file looks them up again.

### Intent commits (`yonk save`, `Yonk-Intent:` trailers)

`yonk save "<message>" [--bead <id>] [--intent <line>] [--staged]` stages
the tracked changes (`git add -u`; `--staged` commits the index as it is)
and commits with three trailers (`yonk_core::trailers`, bead yonk-5ns.6):

```text
fix: cap the cart total

Yonk-Entities: src/cart.ts::total, src/cart.ts::Cart.add
Yonk-Intent: fix: cap the cart total
Bead: yonk-42
```

- `Yonk-Entities:` every entity the commit changes, as `yonk diff --staged`
  lists them: `path::name` (members as `Class.member`), joined by `, `.
  Files Yonk can't split into entities add nothing.
- `Yonk-Intent:` one line saying what the change is for: the message's
  first line, or `--intent`. Newlines are folded to spaces.
- `Bead:` the Beads issue, from `--bead`; left out without it.

The trailers go in the message's last paragraph, joining an existing
trailer block (`Co-Authored-By:`) instead of starting a second one, so
`git interpret-trailers` and `git log --format=%(trailers)` read them.
Parsing follows git: only the last paragraph, only when every line of it
is a `Key: value` trailer; a repeated key keeps its last value.

Conflict packets (`yonk conflicts`) read each side's `Yonk-Intent:` from the
last commit that touched the file and fall back to its subject, so an agent
resolving the conflict sees what both sides meant.

### Merge check hooks (`yonk check --hook`)

`yonk setup` and `yonk init` install five git hooks by default
(`setup::sync_merge_hooks`; `--no-merge-check` skips them, `yonk setup
--uninstall` and `yonk init --undo` remove them). Each runs
`yonk check --hook <name>` (`check::run_hook`), which reads the merged
version of every changed file from the index, since that is what the commit
will hold:

| Hook | When | On a break |
| --- | --- | --- |
| `pre-merge-commit` | `git merge` completed the merge itself; the merged commit is read from git's `GITHEAD_<oid>` variable, since `MERGE_HEAD` is not written yet | stops the commit |
| `pre-commit` | `git commit` concludes a merge after conflicts were resolved (`MERGE_HEAD` exists), or a cherry-pick (`git commit` or `git cherry-pick --continue` while `CHERRY_PICK_HEAD` names the picked commit, outside a rebase), checked as base the picked commit's parent, ours `HEAD`, theirs the picked commit; an ordinary commit is skipped | stops the commit |
| `post-merge` | a merge commit at `HEAD` that `pre-merge-commit` did not already clear (for example a fast-forward to someone else's merge) | reports only |
| `post-commit` | a commit whose `HEAD` reflog entry says `git cherry-pick` made it (`cherry-pick:` or `commit (cherry-pick):`; rebase picks say `rebase (pick)` and are left to `post-rewrite`). The picked commit is `CHERRY_PICK_HEAD`, which git still sets after a clean pick, or else the last `-x` trailer `(cherry picked from commit <oid>)`; without either nothing is checked. Checked as the three-way merge git made (base the picked commit's parent, ours the new commit's parent, theirs the picked commit, merged the new commit), unless `pre-commit` already cleared that pick and tree (`<git dir>/yonk/pick-check-cleared`). An ordinary commit stops after reading that reflog entry | reports only |
| `post-rewrite` | after `git rebase` (also `git pull --rebase`; an amend is skipped): each commit made from exactly one old commit (not a squash), the newest 64, is checked as the three-way merge git made: base the old commit's parent, ours the new parent, theirs the old commit, merged the new commit. The script copies git's `<old> <new>` lines to a file under the git dir and points its own stdin at it, so a user's post-rewrite script after yonk's block still reads them | reports only |

Only a broken reference or duplicate definition counts as a break;
both-edited findings stay silent here, and a merge with no break prints
nothing. A stopping hook prints each finding (file, symbol, message) and the
next step to stderr and exits 3 (`setup::HOOK_EXIT_BREAK`); the hook script
turns only that code into a failed commit, so an older `yonk` without
`--hook` (a usage error, exit 2), a missing `yonk` on `PATH`, or any error of
the check itself lets the commit through: the hooks fail open, like the
driver's fallback to git. Git leaves the merged result in the working tree and
index for the fix. When `pre-merge-commit` clears a merge it writes the merged
commit's id under the git dir so `post-merge` does not check it twice.

Installation keeps existing hooks: yonk's lines live in a marked block; a
shell hook gets the block after its shebang, any other hook is moved to
`<name>.pre-yonk` and chained from a small wrapper, and uninstall reverses
both byte for byte. The hooks directory follows `core.hooksPath`. Hooks are
per repository, so `--global` does not install them. End-to-end coverage:
`crates/yonk/tests/merge_check_hooks.rs`.

### Which files reach the driver (`.gitattributes`, bead yonk-m7lb)

`yonk setup` (and `yonk init`) append a marked block to the root
`.gitattributes`: one `merge=yonk` line per language-pack extension and file
name, manifest, lockfile and changelog glob, plus path patterns for
requirements files named by their directory (`**/requirements/*.txt`,
`**/requirements/*.in`, the same for `constraints/`; yonk-fqdj) and GitHub
Actions workflows (`**/.github/workflows/*.yml`, `*.yaml`; yonk-a03h). Within one attributes file git
takes the last matching line, so the block wins over the repo's own lines
for those files, with exceptions decided in yonk-m7lb and yonk-9m6a:

- **Overridden**: `merge=text`, plain `merge`, `!merge` and macros that set
  them. These only ask for git's line merge, which Yonk refines.
- **Kept**: an explicit `merge=<driver>` naming `union` or a custom driver
  (flask: `CHANGES.rst merge=union`; `*.lock merge=npm-merge-driver`), set
  directly or through a macro, and `-merge` / `merge=binary` (also through
  the `binary` macro), the repo's request to always conflict on the file.
  The block repeats such a line after Yonk's lines (`-merge` for the
  macro), so the repo's setting still wins: the repo chose it on purpose,
  and Yonk only takes files the repo left to git's line merge. A re-run of
  `yonk setup` refreshes the repeated lines. A kept line is repeated only
  while it is the repo's last word: if a later line hands `merge` back to
  the line merge with a pattern that may overlap it (`*.rst merge=union`,
  then `CHANGES.rst merge=text`), it is not, and Yonk's line wins for the
  files it routes.
- Why `-merge` is kept (yonk-9m6a, reversing yonk-m7lb): nestjs marks
  `package-lock.json -diff -merge`. At nest 8f2d169be5ff one side carried
  a renovate bump of oxlint in `package.json` without its lockfile update;
  Yonk merged the lockfile key by key, cleanly, into a lockfile `npm ci`
  rejects against the merged `package.json`. The driver sees one file and
  cannot check the lockfile against the manifest, so the repo's request
  for a conflict (exactly what git does) is the safe answer; `yonk why`
  points such a lockfile at `yonk lock fix`.
- A deeper `.gitattributes` and `$GIT_DIR/info/attributes` outrank the root
  file, so their `merge` lines always win over the block.

`yonk bench` resolves attributes the same way, through one shared function
(`bench::attrs::yonk_lines_for`): on git 2.42+ its Yonk run reads a
synthetic attribute tree whose root `.gitattributes` is followed by exactly
the lines setup writes, deeper files unchanged. On older git (no
`--attr-source`) the repo's in-tree lines outrank the replay's attributes
file, so a merge where the root `.gitattributes` would keep Yonk out of a
file both sides changed is skipped, never counted differently.

## Coordination (`yonk claim`, `yonk who`, `yonk mcp`)

Claims live in the repo's common git dir (`yonk/claims.json`), shared by all
worktrees, with TTLs and file locking. The MCP server exposes the same `claim`
and `who` tools to any agent.

## Later phases

- **Affected tests** (`yonk verify`): map changed entities to the tests that
  reach them, for the merge queue and for CI.
- **Per-branch environments**: one running app and database branch per agent
  branch, so merges are checked against a live system.
