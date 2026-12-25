//! One side moves code out of a function into a new one that it calls, the
//! other edits that code in the old place: the edit goes where the code went
//! (`merge/moved.rs`, bead yonk-cw5k9.14). Each case that must conflict is one
//! small step away from a case that merges, and in each of them git's line
//! merge conflicts: where it doesn't, this rule is not asked.

use std::path::Path;
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

fn both_orders(path: &str, base: &str, mover: &str, other: &str) -> [MergeOutcome; 2] {
    [(mover, other), (other, mover)].map(|(ours, theirs)| {
        let git = line::merge_lines(base, ours, theirs, &line::Labels::default());
        assert!(!git.is_clean(), "git merges this:\n{}", git.text);
        merge_files(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap()
    })
}

#[track_caller]
fn clean(path: &str, base: &str, mover: &str, other: &str, want: &str) {
    for got in both_orders(path, base, mover, other) {
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()));
    }
}

#[track_caller]
fn conflicts(path: &str, base: &str, mover: &str, other: &str) {
    for got in both_orders(path, base, mover, other) {
        assert!(got.conflicts() > 0, "merged clean:\n{got:?}");
    }
}

/// `text` with `from`, which must be there once, replaced.
#[track_caller]
fn swap(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} in\n{text}");
    text.replace(from, to)
}

const TS_BASE: &str = "\
import { send } from './send';
import { audit } from './audit';

export function publish(item: Item, users: User[]) {
  const label = item.title;
  const note = item.note;
  if (users.length) {
    for (const user of users) {
      if (user.active) {
        prepare(user, label);
        send(user);
        log(user, item);
      }
    }
  }
  finish(item, note);
}
";

/// The loop is in `deliver` now, which has no `note`.
const TS_MOVED: &str = "\
import { send } from './send';
import { audit } from './audit';

export function publish(item: Item, users: User[]) {
  const label = item.title;
  const note = item.note;
  if (users.length) {
    deliver(item, users, label);
  }
  finish(item, note);
}

function deliver(item: Item, users: User[], label: string) {
  for (const user of users) {
    if (user.active) {
      prepare(user, label);
      send(user);
      log(user, item);
    }
  }
}
";

/// `text` with the line `line`, which must be there once, replaced by the
/// lines `to`, indented as it is.
#[track_caller]
fn swap_line(text: &str, line: &str, to: &str) -> String {
    let found = text.lines().find(|l| l.trim() == line).unwrap();
    let indent = found.strip_suffix(line).unwrap();
    let to: String = to.lines().map(|l| format!("{indent}{l}\n")).collect();
    swap(text, &format!("\n{found}\n"), &format!("\n{to}"))
}

const SEND: &str = "send(user);";

fn ts_edit(to: &str) -> String {
    swap_line(TS_BASE, SEND, to)
}

#[track_caller]
fn ts_clean(to: &str) {
    let want = swap_line(TS_MOVED, SEND, to);
    clean("a.ts", TS_BASE, TS_MOVED, &ts_edit(to), &want);
}

/// The edit that merges when nothing else is in the way.
const WITH_ITEM: &str = "send(user, item);";

const PY_BASE: &str = "\
from app.access import OldAccess
from app.models import Status


class Request:
    def resolve(self, user):
        found = lookup(user)

        for org in found:
            ctx = load(org)
            if ctx is None:
                continue

            if ctx.status != Status.ACTIVE:
                continue

            if not OldAccess.allows(ctx):
                continue

            if ctx.member is None:
                continue

            return ctx

        return None
";

/// The loop is a function of the module, without its blank lines.
const PY_MOVED: &str = "\
from app.access import OldAccess
from app.models import Status


def resolve_for(user):
    owner = user.owner
    for org in lookup(owner):
        ctx = load(org)
        if ctx is None:
            continue
        if ctx.status != Status.ACTIVE:
            continue
        if not OldAccess.allows(ctx):
            continue
        if ctx.member is None:
            continue
        return ctx
    return None


class Request:
    def resolve(self, user):
        return resolve_for(user)
";

#[test]
fn ts_edit_in_a_namespace_with_crlf_and_a_second_edit() {
    let base = "\
namespace Jobs {
  export async function reset(ctx: Ctx) {
    await ctx.repo.checkout(ctx.main);
  }

  export async function cleanUp(repo: Repo, job: Job, picks: Pick[]) {
    const main = await repo.main(job);
    if (picks.length) {
      const work = picks.map(async pick => {
        switch (pick.type) {
          case 'far':
            await repo.drop(job);
            return;
          case 'near':
            if (repo.dirty) {
              await repo.clean();
              await repo.checkoutMain(main);
            }
            return;
        }
      });
      await Promise.all(work);
      return { done: true };
    }
    return { done: false };
  }
}
"
    .replace('\n', "\r\n");
    let moved = "\
namespace Jobs {
  export async function reset(ctx: Ctx) {
    await ctx.repo.checkout(ctx.main);
  }

  export async function cleanUp(repo: Repo, job: Job, picks: Pick[]) {
    const main = await repo.main(job);
    if (picks.length) {
      await runAll(repo, job, main, picks);
      return { done: true };
    }
    return { done: false };
  }

  async function runAll(repo: Repo, job: Job, main: string, picks: Pick[]) {
    const work = picks.map(async pick => {
      switch (pick.type) {
        case 'far':
          await repo.drop(job);
          return;
        case 'near':
          if (repo.dirty) {
            await repo.clean();
            await repo.checkoutMain(main);
          }
          return;
      }
    });
    await Promise.all(work);
  }
}
"
    .replace('\n', "\r\n");
    let edit = |text: &str| {
        let text = swap(text, "checkoutMain(main)", "checkoutMain(main, job)");
        swap(&text, "checkout(ctx.main)", "checkout(ctx.main, ctx.job)")
    };
    clean("a.ts", &base, &moved, &edit(&base), &edit(&moved));
}

#[test]
fn python_edit_with_a_renamed_import() {
    let edit = |text: &str| text.replace("OldAccess", "NewAccess");
    let (other, want) = (edit(PY_BASE), edit(PY_MOVED));
    clean("a.py", PY_BASE, PY_MOVED, &other, &want);
}

#[test]
fn go_edit() {
    let base = "\
package jobs

func Run(jobs []Job, limit int) error {
\tcheck(limit)
\tif limit > 0 {
\t\tfor _, j := range jobs {
\t\t\tprepare(j)
\t\t\tstart(j)
\t\t\twatch(j, limit)
\t\t}
\t}
\treturn nil
}
";
    let moved = "\
package jobs

func Run(jobs []Job, limit int) error {
\tcheck(limit)
\tif limit > 0 {
\t\tstartAll(jobs, limit)
\t}
\treturn nil
}

func startAll(jobs []Job, limit int) {
\tfor _, j := range jobs {
\t\tprepare(j)
\t\tstart(j)
\t\twatch(j, limit)
\t}
}
";
    let edit = |text: &str| swap_line(text, "start(j)", "start(j, limit)");
    clean("a.go", base, moved, &edit(base), &edit(moved));
}

#[test]
fn ts_edits_whose_names_the_helper_has() {
    ts_clean(WITH_ITEM);
    // An import that nothing hides, more lines, and no new name at all.
    ts_clean("send(audit(user));");
    ts_clean("send(user.id);\nsend(item);");
    ts_clean("send(user.id);");
}

#[test]
fn two_edits_in_the_moved_code() {
    let edit = |text: &str| {
        let text = swap_line(text, SEND, WITH_ITEM);
        swap(&text, "if (user.active) {", "if (user.active && user.id) {")
    };
    clean(
        "a.ts",
        TS_BASE,
        TS_MOVED,
        &edit(TS_BASE),
        &edit(TS_MOVED),
    );
}

#[test]
fn a_local_that_the_helper_lacks() {
    conflicts(
        "a.ts",
        TS_BASE,
        TS_MOVED,
        &ts_edit("send(user, note);"),
    );
}

#[test]
fn a_local_that_the_edit_brings_along() {
    // `count` is new in `publish`, so the helper can't have it.
    let other = swap(
        &ts_edit("send(user, count);"),
        "  const note = item.note;\n",
        "  const note = item.note;\n  const count = users.length;\n",
    );
    conflicts("a.ts", TS_BASE, TS_MOVED, &other);
}

#[test]
fn a_name_that_nothing_shows_to_exist() {
    conflicts(
        "a.ts",
        TS_BASE,
        TS_MOVED,
        &ts_edit("send(user, window);"),
    );
}

#[test]
fn a_helper_local_that_shadows_an_import() {
    let moved = swap(
        TS_MOVED,
        "label: string) {\n",
        "label: string) {\n  const audit = users.length;\n",
    );
    let other = ts_edit("send(audit(user));");
    conflicts("a.ts", TS_BASE, &moved, &other);
}

#[test]
fn a_name_read_only_in_another_block() {
    // `row` of the callback is not in reach of the edited line, in neither
    // place; the outer `row` is one the helper lacks.
    let from = "prepare(user, label);";
    let to = "rows(row => {\n  prepare(user, label);\n});";
    let (base, moved) = (swap_line(TS_BASE, from, to), swap_line(TS_MOVED, from, to));
    let clean_edit = swap_line(&base, SEND, WITH_ITEM);
    let want = swap_line(&moved, SEND, WITH_ITEM);
    clean("a.ts", &base, &moved, &clean_edit, &want);
    let other = swap_line(&base, SEND, "send(user, row);");
    conflicts("a.ts", &base, &moved, &other);
}

#[test]
fn a_name_read_only_in_a_block_that_began_before_the_unchanged_code() {
    let from = "prepare(user, label);";
    let to = "rows(row => {\n  open(row, 1);\n  prepare(row);\n});";
    let base = swap_line(TS_BASE, from, to);
    let moved = swap_line(TS_MOVED, from, &to.replace('1', "2"));
    let edit = |text: &str, to| swap_line(text, SEND, to);
    clean(
        "a.ts",
        &base,
        &moved,
        &edit(&base, WITH_ITEM),
        &edit(&moved, WITH_ITEM),
    );
    let other = edit(&base, "send(user, row);");
    conflicts("a.ts", &base, &moved, &other);
}

#[test]
fn a_new_local_that_hides_what_the_moved_line_reads() {
    // In `publish` the line now calls the local; the helper has the import.
    let note = "const note = item.note;";
    let other = swap_line(
        &ts_edit("send(user.id);"),
        note,
        &format!("{note}\nconst send = item.send;"),
    );
    conflicts("a.ts", TS_BASE, TS_MOVED, &other);
}

#[test]
fn code_twice_in_base() {
    let copy = "\nexport function again(user: User) {\n  open(user);\n  send(user);\n}\n";
    let base = format!("{TS_BASE}{copy}");
    let other = format!("{}{copy}", ts_edit(WITH_ITEM));
    conflicts("a.ts", &base, &format!("{TS_MOVED}{copy}"), &other);
}

#[test]
fn code_twice_in_the_mover() {
    let copy = "\nfunction again(user: User) {\n  open(user);\n  send(user);\n}\n";
    let moved = format!("{TS_MOVED}{copy}");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
}

#[test]
fn the_helper_changed_the_edited_line() {
    let moved = swap_line(TS_MOVED, SEND, "send(user, label);");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
}

#[test]
fn the_helper_changed_a_line_beside_the_edit() {
    for (from, to) in [
        ("prepare(user, label);", "prepare(user);"),
        ("log(user, item);", "log(item, user);"),
    ] {
        let moved = swap(TS_MOVED, from, to);
        conflicts("a.ts", TS_BASE, &moved, &ts_edit("send(user.id);"));
    }
}

#[test]
fn uneven_indentation() {
    let moved = swap_line(TS_MOVED, SEND, "  send(user);");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
}

#[test]
fn an_edit_in_a_string_of_several_lines() {
    let base = "\
def report(user):
    start(user)
    if user.mail:
        text = \"\"\"
        Dear user,
        your job is done.
        Bye.
        \"\"\"
        send(user, text)
    stop(user)
";
    let moved = "\
def report(user):
    start(user)
    if user.mail:
        send_text(user)
    stop(user)


def send_text(user):
    text = \"\"\"
    Dear user,
    your job is done.
    Bye.
    \"\"\"
    send(user, text)
";
    let other = swap(base, "your job is done.", "your job has ended.");
    conflicts("a.py", base, moved, &other);
}

#[test]
fn an_added_return_or_await() {
    for to in [
        "return send(user);",
        "await send(user);",
        "if (!user.id) continue; else send(user);",
    ] {
        conflicts("a.ts", TS_BASE, TS_MOVED, &ts_edit(to));
    }
}

#[test]
fn an_edit_that_sets_a_name() {
    // The helper's own `label` would change, not the one of `publish`.
    conflicts(
        "a.ts",
        TS_BASE,
        TS_MOVED,
        &ts_edit("send(label = user);"),
    );
}

#[test]
fn a_changed_return_value() {
    let edit = |text: &str| swap(text, "            return ctx\n", "            return ctx.id\n");
    let other = edit(PY_BASE);
    // The old function hands the helper's result on: the same edit.
    let base = PY_BASE.replace("            return ctx\n\n", "            return ctx\n");
    let other_base = other.replace("            return ctx.id\n\n", "            return ctx.id\n");
    let moved = swap(PY_MOVED, "    for org in lookup(owner):", "    for org in found:");
    let moved = swap(&moved, "    owner = user.owner\n", "");
    let moved = swap(&moved, "resolve_for(user):", "resolve_for(found):");
    let moved = swap(
        &moved,
        "        return resolve_for(user)\n",
        "        found = lookup(user)\n        return resolve_for(found)\n",
    );
    let want = swap(&moved, "        return ctx\n", "        return ctx.id\n");
    clean("a.py", &base, &moved, &other_base, &want);
    // Here it only looks at whether there is one.
    let moved = swap(
        &moved,
        "        return resolve_for(found)\n",
        "        return Seen(resolve_for(found))\n",
    );
    conflicts("a.py", &base, &moved, &other_base);
}

#[test]
fn a_line_only_added() {
    let to = format!("{SEND}\nlog(user);");
    conflicts("a.ts", TS_BASE, TS_MOVED, &ts_edit(&to));
}

#[test]
fn a_line_only_deleted() {
    conflicts("a.ts", TS_BASE, TS_MOVED, &ts_edit(""));
}

#[test]
fn a_function_that_does_not_call_the_helper() {
    let moved = swap(TS_MOVED, "    deliver(item, users, label);\n", "    open(item);\n");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
}

#[test]
fn a_helper_that_was_there_before() {
    let empty = "\nfunction deliver(item: Item, users: User[], label: string) {\n  open(item);\n}\n";
    let base = format!("{TS_BASE}{empty}");
    let moved = swap(
        TS_MOVED,
        "label: string) {\n",
        "label: string) {\n  open(item);\n",
    );
    let other = format!("{}{empty}", ts_edit(WITH_ITEM));
    conflicts("a.ts", &base, &moved, &other);
}

#[test]
fn code_deleted_not_moved() {
    let (moved, _) = TS_MOVED.split_once("\nfunction deliver").unwrap();
    conflicts("a.ts", TS_BASE, moved, &ts_edit(WITH_ITEM));
}

#[test]
fn edits_side_by_side_without_a_move() {
    let base = "\
class Board:
    def put(self, board):
        try:
            with atomic(writer(Board)):
                if board is not None:
                    save(board)
                store()
        except Failed:
            return None
";
    let ours = swap(
        base,
        "                if board is not None:\n                    save(board)\n",
        "                if board is not None and board.id:\n                    save(board, 1)\n",
    );
    let theirs = swap(base, "writer(Board)", "writer(Grave)");
    conflicts("a.py", base, &ours, &theirs);
}

#[test]
fn another_conflict_in_the_file() {
    let last = "  finish(item, note);\n";
    let moved = swap(TS_MOVED, last, "  finish(item, note, 1);\n");
    let other = swap(&ts_edit(WITH_ITEM), last, "  finish(item, note, 2);\n");
    conflicts("a.ts", TS_BASE, &moved, &other);
}

const CALL: &str = "deliver(item, users, label);";
const HEAD: &str = "function deliver(item: Item, users: User[], label: string) {\n";

/// `TS_MOVED` with another call of the helper, or another first line of it.
#[track_caller]
fn ts_values_differ(call: &str, head: &str) {
    let moved = swap(&swap(TS_MOVED, CALL, call), HEAD, head);
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
}

#[test]
fn a_different_argument_for_the_name() {
    for call in [
        "deliver(item.parent, users, label);",
        "deliver(copy(item), users, label);",
        "deliver(note, users, label);",
        "deliver(...item, users, label);",
        "deliver();",
    ] {
        ts_values_differ(call, HEAD);
    }
}

#[test]
fn swapped_arguments() {
    ts_values_differ("deliver(label, users, item);", HEAD);
}

#[test]
fn a_different_argument_for_what_the_moved_code_loops_over() {
    // `user` is set by the same line, but from other users.
    let moved = swap(TS_MOVED, CALL, "deliver(item, item.admins, label);");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit("send(user.id);"));
}

#[test]
fn a_second_call_with_a_different_argument() {
    let more = "\nfunction again(item: Item, users: User[]) {\n  deliver(item.parent, users, '');\n}\n";
    let moved = format!("{TS_MOVED}{more}");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
    // The same call with the plain names merges.
    let moved = moved.replace("item.parent", "item");
    let want = swap_line(&moved, SEND, WITH_ITEM);
    clean("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM), &want);
}

#[test]
fn a_helper_also_handed_on_as_a_value() {
    let moved = format!("{TS_MOVED}\nregister(deliver);\n");
    conflicts("a.ts", TS_BASE, &moved, &ts_edit(WITH_ITEM));
}

#[test]
fn a_name_that_the_helper_rebinds() {
    ts_values_differ(CALL, &format!("{HEAD}  item = item.parent;\n"));
    ts_values_differ(
        CALL,
        "function deliver(source: Item, users: User[], label: string) {\n  const item = source.parent;\n",
    );
    ts_values_differ(
        CALL,
        "function deliver({ item }: Item, users: User[], label: string) {\n",
    );
}

#[test]
fn a_name_rebound_before_the_call() {
    ts_values_differ(&format!("item = item.parent;\n    {CALL}"), HEAD);
    // Hidden where the call is.
    ts_values_differ(
        "item.parts.forEach(item => deliver(item, users, label));",
        HEAD,
    );
}

const PY_LOOP: &str = "\
def publish(item, users, label):
    begin(item)
    if users:
        for user in users:
            prepare(user, label)
            send(user)
            log(user, item)
    finish(item)
";

const PY_LOOP_MOVED: &str = "\
def publish(item, users, label):
    begin(item)
    if users:
        deliver(item, users, label)
    finish(item)


def deliver(item, users, label):
    for user in users:
        prepare(user, label)
        send(user)
        log(user, item)
";

#[test]
fn python_values_that_differ() {
    let edit = |text: &str| swap_line(text, "send(user)", "send(user, item)");
    let other = edit(PY_LOOP);
    clean("a.py", PY_LOOP, PY_LOOP_MOVED, &other, &edit(PY_LOOP_MOVED));
    let (call, head) = ("        deliver(item, users, label)", "def deliver(item, users, label):");
    let keywords = swap(PY_LOOP_MOVED, call, "        deliver(label=label, users=users, item=item)");
    clean("a.py", PY_LOOP, &keywords, &other, &edit(&keywords));
    for (new_call, new_head) in [
        ("        deliver(item[\"parent\"], users, label)", head),
        ("        deliver(label, users, item)", head),
        ("        deliver(item=label, users=users, label=item)", head),
        ("        deliver(*item, users, label)", head),
        ("        mailer.deliver(item, users, label)", head),
        (
            call,
            "def deliver(source, users, label):\n    item = source[\"parent\"]",
        ),
        (call, "@swapped\ndef deliver(item, users, label):"),
    ] {
        let moved = swap(&swap(PY_LOOP_MOVED, call, new_call), head, new_head);
        conflicts("a.py", PY_LOOP, &moved, &other);
    }
}

const GO_BASE: &str = "\
package jobs

func (s *Server) Run(jobs []Job, limit int) {
\tcheck(limit)
\tif limit > 0 {
\t\tfor _, j := range jobs {
\t\t\ts.prepare(j)
\t\t\ts.start(j)
\t\t\ts.watch(j, limit)
\t\t}
\t}
\tdone(limit)
}
";

const GO_MOVED: &str = "\
package jobs

func (s *Server) Run(jobs []Job, limit int) {
\tcheck(limit)
\tif limit > 0 {
\t\ts.startAll(jobs, limit)
\t}
\tdone(limit)
}

func (s *Server) startAll(jobs []Job, limit int) {
\tfor _, j := range jobs {
\t\ts.prepare(j)
\t\ts.start(j)
\t\ts.watch(j, limit)
\t}
}
";

#[test]
fn go_values_that_differ() {
    let edit = |text: &str| swap_line(text, "s.start(j)", "s.launch(j, limit)");
    let other = edit(GO_BASE);
    clean("a.go", GO_BASE, GO_MOVED, &other, &edit(GO_MOVED));
    for (from, to) in [
        ("s.startAll(jobs, limit)", "s.startAll(jobs, 2*limit)"),
        ("s.startAll(jobs, limit)", "s.pool.startAll(jobs, limit)"),
        ("s.startAll(jobs, limit)", "pool.startAll(jobs, limit)"),
        ("(s *Server) startAll", "(s *Pool) startAll"),
        ("startAll(jobs []Job, limit int) {\n", "startAll(jobs []Job, limit int) {\n\tlimit = 2 * limit\n"),
    ] {
        conflicts("a.go", GO_BASE, &swap(GO_MOVED, from, to), &other);
    }
}

const PY_CLASS: &str = "\
class Board:
    def publish(self, users):
        begin(users)
        if users:
            for user in users:
                prepare(user)
                self.save(user)
                log(user)
        finish(users)
";

/// The loop is a method of the same class.
const PY_CLASS_MOVED: &str = "\
class Board:
    def publish(self, users):
        begin(users)
        if users:
            self.deliver(users)
        finish(users)

    def deliver(self, users):
        for user in users:
            prepare(user)
            self.save(user)
            log(user)
";

#[test]
fn python_self_is_the_same_object_only_in_the_same_class() {
    let edit = |text: &str| swap(text, "self.save(user)", "self.store(user)");
    let other = edit(PY_CLASS);
    clean("a.py", PY_CLASS, PY_CLASS_MOVED, &other, &edit(PY_CLASS_MOVED));
    let method = "\n    def deliver(self, users):";
    for (call, head) in [
        ("Mailer().deliver(users)", "\n\nclass Mailer:\n    def deliver(self, users):"),
        ("self.deliver(users)", "\n\nclass Mailer:\n    def deliver(self, users):"),
        ("Board().deliver(users)", method),
        ("self.next.deliver(users)", method),
        ("self.deliver(users)", "\n    @classmethod\n    def deliver(self, users):"),
        ("self.deliver(users)", "\n    def deliver(self, users):\n        self = self.next"),
    ] {
        let moved = swap(PY_CLASS_MOVED, "self.deliver(users)", call);
        conflicts("a.py", PY_CLASS, &swap(&moved, method, head), &other);
    }
}

#[test]
fn ts_this_is_the_same_object_only_in_the_same_class() {
    let base = "\
class Board {
  publish(users: User[]) {
    begin(users);
    if (users.length) {
      for (const user of users) {
        prepare(user);
        this.save(user);
        log(user);
      }
    }
    finish(users);
  }
}
";
    let moved = "\
class Board {
  publish(users: User[]) {
    begin(users);
    if (users.length) {
      this.deliver(users);
    }
    finish(users);
  }

  deliver(users: User[]) {
    for (const user of users) {
      prepare(user);
      this.save(user);
      log(user);
    }
  }
}
";
    let edit = |text: &str| swap(text, "this.save(user)", "this.store(user)");
    let other = edit(base);
    clean("a.ts", base, moved, &other, &edit(moved));
    let method = "\n  deliver(users: User[]) {";
    for (call, head) in [
        ("new Mailer().deliver(users)", "}\n\nclass Mailer {\n  deliver(users: User[]) {"),
        ("this.next.deliver(users)", method),
        ("run(function () { this.deliver(users); })", method),
        ("this.deliver(users)", "\n  static deliver(users: User[]) {"),
    ] {
        let moved = swap(moved, "this.deliver(users)", call);
        conflicts("a.ts", base, &swap(&moved, method, head), &other);
    }
}

#[test]
fn a_loop_header_kept_word_for_word_over_other_values() {
    // A line the helper changed parts the edit from the loop's header.
    let moved = swap(TS_MOVED, "if (user.active) {", "if (user.active > 0) {");
    let other = ts_edit("send(user.id);");
    let want = swap_line(&moved, SEND, "send(user.id);");
    clean("a.ts", TS_BASE, &moved, &other, &want);
    let moved = swap(&moved, CALL, "deliver(item, item.admins, label);");
    conflicts("a.ts", TS_BASE, &moved, &other);
}

#[test]
fn an_edit_that_sets_a_name_through_a_cast() {
    for to in [
        "send((label as any) = user);",
        "send((label satisfies string) = user);",
        "send((<any>label) = user);",
        "(label as any)++;",
        "send(((label as any)!) = user);",
    ] {
        conflicts("a.ts", TS_BASE, TS_MOVED, &ts_edit(to));
    }
    // A cast that only reads.
    ts_clean("send(item as any);");
    ts_clean("send(<any>item);");
}

/// A Go function with the parameter `param` in it and, when `moved`, in the
/// helper that has its loop. `first` is the loop's first line. The edits use a
/// name only if the file declares it or the loop reads it.
fn go_param(param: &str, first: &str, moved: bool) -> String {
    let name = param.split(' ').next().unwrap();
    let body = |tabs: &str| {
        format!(
            "{tabs}for _, j := range list {{\n{tabs}\t{first}\n{tabs}\tstart(j)\n{tabs}\twatch(j, {name})\n{tabs}}}\n"
        )
    };
    let (inner, helper) = if moved {
        let head = format!("\nfunc startAll(list []Job, {param}) {{\n");
        (
            format!("\t\tstartAll(list, {name})\n"),
            format!("{head}{}}}\n", body("\t")),
        )
    } else {
        (body("\t\t"), String::new())
    };
    format!(
        "package jobs\n\ntype Options struct{{ Count int }}\n\nfunc fill(to any) {{}}\nfunc grow(to any) {{}}\nfunc run(f any) {{}}\n\nfunc Run(list []Job, {param}) {{\n\tcheck({name})\n\tif ready() {{\n{inner}\t}}\n\tdone({name})\n}}\n{helper}"
    )
}

#[track_caller]
fn go_param_conflicts(param: &str, first: &str, to: &str) {
    let base = go_param(param, first, false);
    let other = swap_line(&base, "start(j)", to);
    conflicts("a.go", &base, &go_param(param, first, true), &other);
}

#[track_caller]
fn go_param_clean(param: &str, first: &str, to: &str) {
    let edit = |text: &str| swap_line(text, "start(j)", to);
    let (base, moved) = (go_param(param, first, false), go_param(param, first, true));
    clean("a.go", &base, &moved, &edit(&base), &edit(&moved));
}

#[test]
fn go_edits_that_could_change_a_parameter_held_by_value() {
    for to in [
        "opts.Count = 1",
        "opts.Count++",
        "(opts).Count++",
        "opts.Sizes[0] = 1",
        "fill(&opts)",
        "fill(&opts.Count)",
        "opts.add(j)",
        "run(opts.add)",
    ] {
        go_param_conflicts("opts Options", "prepare(j)", to);
    }
    go_param_clean("opts Options", "prepare(j)", "start(j, opts)");
}

#[test]
fn go_edits_of_a_name_the_line_already_used() {
    // The names of the line are the same before and after.
    let base = go_param("opts Options", "prepare(j)", false).replace("start(j)", "use(opts.Count)");
    let moved = go_param("opts Options", "prepare(j)", true).replace("start(j)", "use(opts.Count)");
    let other = swap_line(&base, "use(opts.Count)", "opts.Count++");
    conflicts("a.go", &base, &moved, &other);
}

#[test]
fn go_types_that_may_be_copies() {
    for (param, to) in [
        ("opts [3]int", "opts[0] = 1"),
        ("opts [3]int", "fill(opts[:])"),
        ("opts pkg.Options", "opts.add(j)"),
        ("opts Options[int]", "opts.add(j)"),
        ("opts interface{ add(Job) }", "opts.add(j)"),
    ] {
        go_param_conflicts(param, "prepare(j)", to);
    }
}

#[test]
fn go_address_of_a_shared_parameter() {
    // The variable itself is the helper's own, whatever it points to.
    for param in ["jobs []Job", "jobs map[int]Job", "jobs *Jobs"] {
        go_param_conflicts(param, "prepare(j)", "grow(&jobs)");
    }
}

#[test]
fn go_edits_through_another_name_for_a_copy() {
    for (first, to) in [
        ("p := &opts", "p.Count = 1"),
        ("p := &opts.Count", "*p = 1"),
        ("p := func() { opts.Count++ }", "p()"),
        ("p := opts.add", "p(j)"),
        ("var p = opts.add", "p(j)"),
    ] {
        // The line reads `p` before the edit too, so only the copy differs.
        let base = go_param("opts Options", first, false).replace("start(j)", "start(j, p)");
        let moved = go_param("opts Options", first, true).replace("start(j)", "start(j, p)");
        let other = swap_line(&base, "start(j, p)", to);
        conflicts("a.go", &base, &moved, &other);
    }
    let shared = |moved| go_param("jobs []Job", "p := &jobs", moved).replace("start(j)", "start(j, p)");
    let base = shared(false);
    let other = swap_line(&base, "start(j, p)", "*p = nil");
    conflicts("a.go", &base, &shared(true), &other);
}

#[test]
fn go_alias_of_a_variadic_parameter() {
    let text = |moved: bool| {
        go_param("rest ...Job", "p := &rest", moved)
            .replace("startAll(list, rest)", "startAll(list, rest...)")
            .replace("start(j)", "start(j, p)")
            .replace("watch(j, rest)", "watch(j)")
    };
    let (base, moved) = (text(false), text(true));
    let other = swap_line(&base, "start(j, p)", "*p = nil");
    conflicts("a.go", &base, &moved, &other);
}

#[test]
fn go_edits_of_what_a_parameter_shares() {
    for (param, to) in [
        ("opts *Options", "opts.Count = 1"),
        ("opts *Options", "fill(&opts.Count)"),
        ("opts *Options", "opts.add(j)"),
        ("opts *Options", "*opts = Options{}"),
        ("jobs []Job", "jobs[0].n = 1"),
        ("jobs map[int]Job", "jobs[0] = j"),
    ] {
        go_param_clean(param, "prepare(j)", to);
    }
}

#[test]
fn go_receivers_by_pointer_and_by_value() {
    let edit = |text: &str, to: &str| swap_line(text, "s.start(j)", to);
    let by_value = |text: &str, method: &str| {
        swap(text, &format!("(s *Server) {method}("), &format!("(s Server) {method}("))
    };
    // Shared.
    let other = edit(GO_BASE, "s.count++");
    clean("a.go", GO_BASE, GO_MOVED, &other, &edit(GO_MOVED, "s.count++"));

    // `start` is a plain function here, to leave the receiver out of the edit.
    let plain = |text: &str| {
        let text = swap(text, "package jobs\n", "package jobs\n\nfunc fill(to any) {}\n");
        swap(&text, "s.start(j)", "start(j)")
    };
    let to_plain = |text: &str, to: &str| swap_line(&plain(text), "start(j)", to);
    let value_base = by_value(GO_BASE, "Run");
    for (base, moved) in [
        (GO_BASE, by_value(GO_MOVED, "startAll")),
        (&value_base[..], by_value(GO_MOVED, "Run")),
    ] {
        let other = to_plain(base, "start(j, limit)");
        conflicts("a.go", &plain(base), &plain(&moved), &other);
    }

    // By value on both.
    let moved = by_value(&by_value(GO_MOVED, "Run"), "startAll");
    let (base, moved) = (plain(&value_base), plain(&moved));
    for to in ["s.count++", "s.add(j)", "fill(&s)"] {
        conflicts("a.go", &base, &moved, &swap_line(&base, "start(j)", to));
    }
    let edit = |text: &str| swap_line(text, "start(j)", "start(j, s)");
    clean("a.go", &base, &moved, &edit(&base), &edit(&moved));
}

/// One small function in three languages: `make` sets `state` before a
/// condition, the loop uses it, and `last` is the old function's last line.
/// When `moved`, the loop is in a helper that starts with the line `helper`.
struct Twice {
    path: &'static str,
    /// Where the lines go: `MAKE`, `LOOP`, `LAST` and `HELPER`.
    base: &'static str,
    moved: &'static str,
    line: &'static str,
}

const TWICE_GO: Twice = Twice {
    path: "a.go",
    base: "package jobs\n\nfunc Run(list []Job) {\n\tMAKE\n\tif ready() {\n\t\tfor _, j := range list {\n\t\t\tprepare(j)\n\t\t\tuse(state.Count)\n\t\t\twatch(j)\n\t\t}\n\t}\n\tLAST\n}\n",
    moved: "package jobs\n\nfunc Run(list []Job) {\n\tMAKE\n\tif ready() {\n\t\tstartAll(list)\n\t}\n\tLAST\n}\n\nfunc startAll(list []Job) {\n\tHELPER\n\tfor _, j := range list {\n\t\tprepare(j)\n\t\tuse(state.Count)\n\t\twatch(j)\n\t}\n}\n",
    line: "use(state.Count)",
};

const TWICE_PY: Twice = Twice {
    path: "a.py",
    base: "def run(item, users):\n    MAKE\n    if users:\n        for user in users:\n            prepare(user)\n            show(user, state.limit)\n            log(user)\n    LAST\n",
    moved: "def run(item, users):\n    MAKE\n    if users:\n        start_all(item, users)\n    LAST\n\n\ndef start_all(item, users):\n    HELPER\n    for user in users:\n        prepare(user)\n        show(user, state.limit)\n        log(user)\n",
    line: "show(user, state.limit)",
};

const TWICE_TS: Twice = Twice {
    path: "a.ts",
    base: "function run(item: Item, users: User[]) {\n  MAKE\n  if (users.length) {\n    for (const user of users) {\n      prepare(user);\n      show(user, state.count);\n      log(user);\n    }\n  }\n  LAST\n}\n",
    moved: "function run(item: Item, users: User[]) {\n  MAKE\n  if (users.length) {\n    startAll(item, users);\n  }\n  LAST\n}\n\nfunction startAll(item: Item, users: User[]) {\n  HELPER\n  for (const user of users) {\n    prepare(user);\n    show(user, state.count);\n    log(user);\n  }\n}\n",
    line: "show(user, state.count);",
};

impl Twice {
    /// Base, the mover and the edit. `kept` are the lines `MAKE` and `LAST`
    /// of the old function after the move.
    fn versions(&self, make: &str, last: &str, helper: &str, kept: [&str; 2], to: &str) -> [String; 3] {
        let base = self.base.replace("MAKE", make).replace("LAST", last);
        let moved = self.moved.replace("MAKE", kept[0]).replace("LAST", kept[1]);
        let other = swap_line(&base, self.line, to);
        [base, moved.replace("HELPER", helper), other]
    }

    #[track_caller]
    fn conflicts(&self, make: &str, last: &str, helper: &str, kept: [&str; 2], to: &str) {
        let [base, moved, other] = self.versions(make, last, helper, kept, to);
        conflicts(self.path, &base, &moved, &other);
    }

    #[track_caller]
    fn clean(&self, make: &str, last: &str, helper: &str, kept: [&str; 2], to: &str) {
        let [base, moved, other] = self.versions(make, last, helper, kept, to);
        clean(self.path, &base, &moved, &other, &swap_line(&moved, self.line, to));
    }
}

#[test]
fn go_an_object_that_both_functions_make() {
    let make = "state := defaults()";
    for to in ["state.Count++", "state.add(j)", "use(state.Count, j)"] {
        TWICE_GO.conflicts(make, "done(state)", make, [make, "done(state)"], to);
    }
    // By the same function, from something else.
    let (make, helper) = ("state := load(1)", "state := load(2)");
    TWICE_GO.conflicts(make, "done(state)", helper, [make, "done(state)"], "state.Count++");
}

#[test]
fn python_an_object_that_both_functions_make() {
    let make = "state = Stats()";
    for to in ["state.limit += 1", "state.add(user)", "show(user, state.limit, state)"] {
        TWICE_PY.conflicts(make, "done(state)", make, [make, "done(state)"], to);
    }
    let (make, helper) = ("state = Stats(item)", "state = Stats(users)");
    TWICE_PY.conflicts(make, "done(state)", helper, [make, "done(state)"], "state.limit += 1");
}

#[test]
fn ts_an_object_that_both_functions_make() {
    for make in ["const state = create(item);", "const state = { count: 0 };"] {
        for to in ["state.count++;", "state.seen.push(user);"] {
            TWICE_TS.conflicts(make, "done(state);", make, [make, "done(state);"], to);
        }
    }
    let (make, helper) = ("const state = create(item);", "const state = create(users);");
    TWICE_TS.conflicts(make, "done(state);", helper, [make, "done(state);"], "state.count++;");
}

#[test]
fn an_object_made_twice_under_another_name() {
    // The old function has no `state` any more, but still an object like it.
    let make = "const state = create(item);";
    for kept in [
        ["const mine = create(item);", "done(mine);"],
        ["begin();", "done(create(item));"],
    ] {
        TWICE_TS.conflicts(make, "done(state);", make, kept, "state.count++;");
    }
}

#[test]
fn an_object_reached_from_one_made_twice() {
    // The moved code itself sets `part`, but takes it out of `state`.
    let part = |text: &str| {
        let text = text.replace("prepare(user);", "const part = state.part;");
        text.replace("show(user, state.count);", "show(user, part.count);")
    };
    let make = "const state = create(item);";
    let kept = [make, "done(state);"];
    let [base, moved, _] = TWICE_TS.versions(make, kept[1], make, kept, "");
    let (base, moved) = (part(&base), part(&moved));
    let other = swap_line(&base, "show(user, part.count);", "part.count++;");
    conflicts("a.ts", &base, &moved, &other);
}

#[test]
fn an_object_put_into_one_made_in_the_moved_code() {
    let make = "const state = create(item);";
    let kept = [make, "done(state);"];
    let [base, moved, _] = TWICE_TS.versions(make, kept[1], make, kept, "");
    for (first, to) in [
        ("const box = {}; box.of = state;", "box.of.count++;"),
        ("const box = []; box.push(state);", "box[0].count++;"),
        ("const box = () => { state.count++; };", "box();"),
        ("function box() { state.count++; }", "box();"),
    ] {
        let first = first.replace("; box.", ";\nbox.");
        let set = |text: &str| {
            let text = swap_line(text, "prepare(user);", &first);
            swap_line(&text, TWICE_TS.line, "show(user, box);")
        };
        let (base, moved) = (set(&base), set(&moved));
        let other = swap_line(&base, "show(user, box);", to);
        conflicts("a.ts", &base, &moved, &other);
    }
}

#[test]
fn an_object_handed_back_made_twice() {
    let make = "const state = create(item);";
    let kept = ["begin();", "return create(item);"];
    TWICE_TS.conflicts(make, "return state;", make, kept, "state.count++;");
}

#[test]
fn a_helper_that_reworks_what_the_moved_code_starts_from() {
    // Nothing in `run` has the users or a state any more.
    let base = "\
def run(self):
    found = self.find()
    if not found:
        return None

    for user in found:
        name = user.name
        state = load(user)
        if state is None:
            continue

        if not Old.allows(state):
            continue

        return state
    return None
";
    let moved = "\
@everywhere
def first_state(item):
    owner = item.owner
    found = lookup(owner) if owner else None
    if not found:
        return None

    for user in found:
        state = load(user)
        if state is None:
            continue
        if not Old.allows(state):
            continue
        return state
    return None


def run(self):
    return first_state(self.item)
";
    let (base, moved) = (format!("import Old\n\n\n{base}"), format!("import Old\n\n\n{moved}"));
    let edit = |text: &str| text.replace("Old", "New");
    clean("a.py", &base, &moved, &edit(&base), &edit(&moved));
    // Here `run` loads one more for itself.
    let twice = swap(&moved, "    return first_state(self.item)\n", "    first_state(self.item)\n    return load(self.item)\n");
    conflicts("a.py", &base, &twice, &edit(&base));
}

#[test]
fn an_object_copied_before_it_is_passed() {
    let part = |text: &str| {
        let text = text.replace("prepare(user);", "const part = item.part;");
        text.replace("show(user, state.count);", "show(user, part.count);")
    };
    let [base, moved, _] =
        TWICE_TS.versions("begin();", "done(item);", "begin();", ["begin();", "done(item);"], "");
    let (base, moved) = (part(&base), part(&moved));
    let edit = |text: &str| swap_line(text, "show(user, part.count);", "part.count++;");
    clean("a.ts", &base, &moved, &edit(&base), &edit(&moved));
    let call = "startAll(item, users);";
    for to in [
        "item = copy(item);\nstartAll(item, users);",
        "startAll(copy(item), users);",
    ] {
        conflicts("a.ts", &base, &swap_line(&moved, call, to), &edit(&base));
    }
}

#[test]
fn an_object_made_twice_right_above_the_loop() {
    // The line that makes it is part of the unchanged code.
    let make = "const state = create(item);";
    let [base, moved, _] =
        TWICE_TS.versions("begin();", "end();", make, ["begin();", "end();"], "");
    let base = swap(
        &base,
        "    for (const user of users) {\n",
        &format!("    {make}\n    for (const user of users) {{\n"),
    );
    let base = swap(&base, "    }\n  }\n", "    }\n    done(state);\n  }\n");
    let other = swap_line(&base, TWICE_TS.line, "state.count++;");
    for kept in [
        format!("{make}\nstartAll(item, users);\ndone(state);"),
        "startAll(item, users);\ndone(create(item));".to_owned(),
    ] {
        let moved = swap_line(&moved, "startAll(item, users);", &kept);
        conflicts("a.ts", &base, &moved, &other);
    }
}

#[test]
fn an_object_that_the_helper_makes_at_every_call() {
    let make = "const state = create(item);";
    let [base, moved, _] = TWICE_TS.versions(make, "end();", make, ["begin();", "end();"], "");
    let base = base.replace("if (users.length) {", "while (more()) {");
    let moved = moved.replace("if (users.length) {", "while (more()) {");
    let other = swap_line(&base, TWICE_TS.line, "state.count++;");
    conflicts("a.ts", &base, &moved, &other);
}

#[test]
fn an_object_that_a_second_new_function_makes() {
    let make = "const state = create(item);";
    let more = "\nfunction stop(item: Item) {\n  const state = create(item);\n  done(state);\n}\n";
    let [base, moved, other] =
        TWICE_TS.versions(make, "done(state);", make, ["begin();", "stop(item);"], "state.count++;");
    conflicts("a.ts", &base, &format!("{moved}{more}"), &other);
}

#[test]
fn an_object_that_moved_along() {
    // Only the helper has it now, as only the loop had before.
    TWICE_GO.clean("state := defaults()", "end()", "state := defaults()", ["begin()", "end()"], "state.Count++");
    TWICE_PY.clean("state = Stats()", "end()", "state = Stats()", ["begin()", "end()"], "state.limit += 1");
    let make = "const state = create(item);";
    TWICE_TS.clean(make, "end();", make, ["begin();", "end();"], "state.count++;");
}

#[test]
fn a_loop_split_in_two_over_new_objects() {
    // Each loop loads its own users, so the second doesn't see the change.
    let base = "\
function run(ids: Id[]) {
  begin();
  if (ids.length) {
    for (const user of load(ids)) {
      prepare(user);
      show(user.count);
      log(user);
      done(user);
    }
  }
  end();
}
";
    let moved = "\
function run(ids: Id[]) {
  begin();
  if (ids.length) {
    startAll(ids);
    for (const user of load(ids)) {
      done(user);
    }
  }
  end();
}

function startAll(ids: Id[]) {
  for (const user of load(ids)) {
    prepare(user);
    show(user.count);
    log(user);
  }
}
";
    let other = swap_line(base, "show(user.count);", "user.count++;");
    conflicts("a.ts", base, moved, &other);
}

#[test]
fn a_parameter_with_a_default() {
    // Called with `undefined`, the helper has something else in `item`.
    for head in ["item: Item = EMPTY", "item = EMPTY"] {
        ts_values_differ(CALL, &swap(HEAD, "item: Item", head));
    }
    // The parameters after it still count.
    let moved = swap(TS_MOVED, HEAD, &swap(HEAD, "item: Item", "item: Item = EMPTY"));
    let edit = |text: &str| swap_line(text, SEND, "send(user, label);");
    let base = swap(TS_BASE, "log(user, item);", "log(user);");
    let moved = swap(&moved, "log(user, item);", "log(user);");
    clean("a.ts", &base, &moved, &edit(&base), &edit(&moved));
}

/// `PY_CLASS` with `send(user)` in the loop, which then doesn't need `self`.
fn py_method(moved: bool) -> String {
    if !moved {
        let text = swap(PY_CLASS, "self.save(user)", "send(user)");
        return format!("__limit = 3\n\n\n{text}");
    }
    "\
__limit = 3


class Board:
    def publish(self, users):
        begin(users)
        if users:
            deliver(users)
        finish(users)


def deliver(users):
    for user in users:
        prepare(user)
        send(user)
        log(user)
"
    .to_owned()
}

#[test]
fn python_private_names_outside_their_class() {
    // In `Board`, `__key` is `_Board__key`; in the module it is itself.
    let (base, moved) = (py_method(false), py_method(true));
    for to in [
        "send(user.__key)",
        "send(user, __limit)",
        "send(user, __size=1)",
    ] {
        conflicts("a.py", &base, &moved, &swap_line(&base, "send(user)", to));
    }
    for to in ["send(user.key)", "send(user.__key__)", "send(user._key)"] {
        let edit = |text: &str| swap_line(text, "send(user)", to);
        clean("a.py", &base, &moved, &edit(&base), &edit(&moved));
    }
}

#[test]
fn python_private_names_in_the_same_class() {
    for to in ["self.save(user.__key)", "self.__save(user)"] {
        let edit = |text: &str| swap_line(text, "self.save(user)", to);
        let (other, want) = (edit(PY_CLASS), edit(PY_CLASS_MOVED));
        clean("a.py", PY_CLASS, PY_CLASS_MOVED, &other, &want);
    }
}

#[test]
fn python_private_names_in_a_renamed_class() {
    // `_Board__key` was meant, not `_Table__key`.
    let moved = swap(PY_CLASS_MOVED, "class Board:", "class Table:");
    let other = swap_line(PY_CLASS, "self.save(user)", "self.save(user.__key)");
    conflicts("a.py", PY_CLASS, &moved, &other);
}

/// A method with a loop. `moved`: the loop is in a function of the file, or
/// in a method when `method`.
fn ts_method(moved: bool, method: bool) -> String {
    let body = |pad: &str| {
        format!(
            "{pad}for (const user of users) {{\n{pad}  prepare(user);\n{pad}  send(user);\n{pad}  log(user);\n{pad}}}\n"
        )
    };
    let (inner, inside, after) = match (moved, method) {
        (false, _) => (body("      "), String::new(), String::new()),
        (true, true) => (
            "      this.deliver(users);\n".to_owned(),
            format!("\n  deliver(users: Board[]) {{\n{}  }}\n", body("    ")),
            String::new(),
        ),
        (true, false) => (
            "      deliver(users);\n".to_owned(),
            String::new(),
            format!("\nfunction deliver(users: Board[]) {{\n{}}}\n", body("  ")),
        ),
    };
    format!(
        "\
class Base {{
  protected rank = 0;
}}

class Board extends Base {{
  #key = 1;
  private secret = 2;
  open = 3;

  constructor(private readonly owner: string) {{
    super();
  }}

  publish(users: Board[]) {{
    begin(users);
    if (users.length) {{
{inner}    }}
    finish(users);
  }}
{inside}}}
{after}"
    )
}

#[test]
fn ts_private_members_only_in_the_same_class() {
    let base = ts_method(false, false);
    let (function, method) = (ts_method(true, false), ts_method(true, true));
    for to in [
        "send(user.#key);",
        "send(user.secret);",
        "send(user.owner);",
        "send(user.rank);",
    ] {
        let edit = |text: &str| swap_line(text, SEND, to);
        conflicts("a.ts", &base, &function, &edit(&base));
        clean("a.ts", &base, &method, &edit(&base), &edit(&method));
    }
    let edit = |text: &str| swap_line(text, SEND, "send(user.open);");
    clean("a.ts", &base, &function, &edit(&base), &edit(&function));
}

const FIRST_BASE: &str = "\
class Request:
    def resolve(self, user):
        found = lookup(user)
        for org in found:
            ctx = load(org)
            if ctx.ok:
                note(ctx)
                return STOPPED
            log(ctx)


STOPPED = 1
FAILED = 2
";

const FIRST_MOVED: &str = "\
class Request:
    def resolve(self, user):
        found = lookup(user)
        return first(found)


def first(found):
    for org in found:
        ctx = load(org)
        if ctx.ok:
            note(ctx)
            return STOPPED
        log(ctx)


STOPPED = 1
FAILED = 2
";

#[test]
fn a_changed_return_value_that_another_caller_sees() {
    let edit = |text: &str| swap(text, "return STOPPED", "return FAILED");
    clean(
        "a.py",
        FIRST_BASE,
        FIRST_MOVED,
        &edit(FIRST_BASE),
        &edit(FIRST_MOVED),
    );

    // A new caller that looks at the result, or hands it on to one that may.
    for caller in [
        "return first(team.orgs) == STOPPED",
        "return first(team.orgs)",
    ] {
        let moved = format!("{FIRST_MOVED}\n\ndef is_stopped(team):\n    {caller}\n");
        conflicts("a.py", FIRST_BASE, &moved, &edit(FIRST_BASE));
    }

    // A function that was there, with a loop of its own until now.
    let own = "\n\ndef is_stopped(team):\n    for org in team.orgs:\n        \
               if load(org).ok:\n            return True\n    return False\n";
    let switched = "\n\ndef is_stopped(team):\n    return first(team.orgs) == STOPPED\n";
    let base = format!("{FIRST_BASE}{own}");
    let moved = format!("{FIRST_MOVED}{switched}");
    conflicts("a.py", &base, &moved, &edit(&base));

    // Handed on as a value, anyone may call it.
    let moved = format!("{FIRST_MOVED}\n\nHANDLERS = [first]\n");
    conflicts("a.py", FIRST_BASE, &moved, &edit(FIRST_BASE));
}

/// The end is longer than the loop: git keeps that in place, not the loop.
const LIMIT_BASE: &str = "\
package a

func Run(jobs []*Job, base int) {
\tlimit := base * 2
\topen(base)
\tcheck(base)
\tfor _, j := range jobs {
\t\tprepare(j, limit)
\t\tstart(j)
\t\tlog(j)
\t}
\tdone(limit)
\tflush()
\treport()
\tnotify()
\tstop()
\tleave()
}
";

const LIMIT_MOVED: &str = "\
package a

func Run(jobs []*Job, base int) {
\tlimit := base * 2
\topen(base)
\tcheck(base)
\tstartAll(jobs, base)
\tdone(limit)
\tflush()
\treport()
\tnotify()
\tstop()
\tleave()
}

func startAll(jobs []*Job, base int) {
\tlimit := base * 2
\tfor _, j := range jobs {
\t\tprepare(j, limit)
\t\tstart(j)
\t\tlog(j)
\t}
}
";

#[test]
fn an_edited_line_that_both_functions_have_now() {
    let start = |text: &str| swap(text, "start(j)", "start(j, 1)");
    let other = start(LIMIT_BASE);
    clean("a.go", LIMIT_BASE, LIMIT_MOVED, &other, &start(LIMIT_MOVED));
    // An edit of a line that only the old function has is no matter.
    let flush = |text: &str| swap(text, "flush()", "flush(base)");
    let want = flush(&start(LIMIT_MOVED));
    clean("a.go", LIMIT_BASE, LIMIT_MOVED, &flush(&other), &want);

    for (from, to) in [
        ("limit := base * 2", "limit := base * 3"),
        // The copy in the helper misses these as well.
        ("limit := base * 2\n", "limit := base * 2\n\tlimit++\n"),
        ("\topen(base)\n", "\topen(base)\n\tlimit++\n"),
        ("\topen(base)\n", "\tlimit = open(base)\n"),
    ] {
        conflicts("a.go", LIMIT_BASE, LIMIT_MOVED, &swap(&other, from, to));
    }
    // The copied line right above the loop, which the edit there relies on.
    let near = |text: &str| swap(text, "\topen(base)\n\tcheck(base)\n", "");
    let near_edit = swap(&near(LIMIT_BASE), "start(j)", "start(j, base)");
    let want = swap(&near(LIMIT_MOVED), "start(j)", "start(j, base)");
    clean("a.go", &near(LIMIT_BASE), &near(LIMIT_MOVED), &near_edit, &want);
    let both = swap(&near_edit, "base * 2", "base * 3");
    conflicts("a.go", &near(LIMIT_BASE), &near(LIMIT_MOVED), &both);
    // Neither does it matter to whom the copy went: here a second new function.
    let line = "\tlimit := base * 2\n\tfor";
    let moved = swap(LIMIT_MOVED, line, "\tlimit := half(base)\n\tfor");
    let moved = swap(&moved, "\tdone(limit)\n", "\tfinish(base)\n\tdone(limit)\n");
    let moved = format!("{moved}\nfunc finish(base int) {{\n\tlimit := base * 2\n\tlog(limit)\n}}\n");
    let both = swap(&other, "limit := base * 2", "limit := base * 3");
    conflicts("a.go", LIMIT_BASE, &moved, &both);
}

#[test]
fn ts_an_edited_line_that_both_functions_have_now() {
    let base = "\
export function publish(item: Item, users: User[]) {
  const state = create(item);
  open(item);
  for (const user of users) {
    prepare(user, state);
    send(user);
    log(user, item);
  }
  finish(state);
  flush();
  report();
  notify();
  stop();
  leave();
}
";
    let moved = "\
export function publish(item: Item, users: User[]) {
  const state = create(item);
  open(item);
  deliver(item, users);
  finish(state);
  flush();
  report();
  notify();
  stop();
  leave();
}

function deliver(item: Item, users: User[]) {
  const state = create(item);
  for (const user of users) {
    prepare(user, state);
    send(user);
    log(user, item);
  }
}
";
    let send = |text: &str| swap(text, SEND, WITH_ITEM);
    clean("a.ts", base, moved, &send(base), &send(moved));
    let other = swap(&send(base), "create(item)", "create(item, 1)");
    conflicts("a.ts", base, moved, &other);
}

#[test]
fn ts_new_target_in_the_edit() {
    conflicts("a.ts", TS_BASE, TS_MOVED, &ts_edit("send(user, new.target);"));
}

const INVOICE_BASE: &str = "\
def invoice(lines):
    check(lines)
    if lines:
        amount = 0
        for line in lines:
            note(line)
            amount += line.price
            log(line)
        return amount
    return 0
";

const INVOICE_MOVED: &str = "\
def invoice(lines):
    check(lines)
    if lines:
        return total_of(lines)
    return 0


def total_of(lines):
    amount = 0
    for line in lines:
        note(line)
        amount += line.price
        log(line)
    return amount
";

#[test]
fn an_existing_function_gets_the_local_that_the_helper_returns() {
    let line = "amount += line.price";
    let edit = |text: &str| swap_line(text, line, "amount += line.price * line.count");
    let (other, want) = (edit(INVOICE_BASE), edit(INVOICE_MOVED));
    clean("a.py", INVOICE_BASE, INVOICE_MOVED, &other, &want);

    let own = "\n\ndef report(lines):\n    total = 0\n    for each in lines:\n        \
               total += each.price\n    return total\n";
    let switched = "\n\ndef report(lines):\n    return total_of(lines)\n";
    conflicts(
        "a.py",
        &format!("{INVOICE_BASE}{own}"),
        &format!("{INVOICE_MOVED}{switched}"),
        &format!("{other}{own}"),
    );
}

/// `TS_BASE` and `TS_MOVED`, each with more code at the end, and an edit that
/// only changes what the loop does.
const SIDE_EFFECTS: [&str; 2] = ["send(user.open);", WITH_ITEM];

#[track_caller]
fn ts_more_conflicts(was: &str, now: &str) {
    for to in SIDE_EFFECTS {
        let (base, moved) = (format!("{TS_BASE}{was}"), format!("{TS_MOVED}{now}"));
        conflicts("a.ts", &base, &moved, &swap_line(&base, SEND, to));
    }
}

#[track_caller]
fn ts_more_clean(was: &str, now: &str) {
    for to in SIDE_EFFECTS {
        let (base, moved) = (format!("{TS_BASE}{was}"), format!("{TS_MOVED}{now}"));
        let want = swap_line(&moved, SEND, to);
        clean("a.ts", &base, &moved, &swap_line(&base, SEND, to), &want);
    }
}

/// A function of base with a loop of its own.
const RESEND: &str = "
export function resend(item: Item, users: User[], label: string) {
  users.forEach(u => mail(u, item, label));
}
";

/// The same function, calling the helper instead.
const RESEND_CALLS: &str = "
export function resend(item: Item, users: User[], label: string) {
  deliver(item, users, label);
}
";

#[test]
fn an_existing_function_gets_a_side_effect() {
    ts_more_clean(RESEND, RESEND);
    ts_more_conflicts(RESEND, RESEND_CALLS);
}

#[test]
fn go_an_existing_function_gets_a_side_effect() {
    let edit = |text: &str| swap_line(text, "start(j)", "start(j, 1)");
    let func = |line: &str| format!("\nfunc Again(jobs []*Job, base int) {{\n\t{line}\n}}\n");
    let base = format!("{LIMIT_BASE}{}", func("each(jobs, base)"));
    let same = format!("{LIMIT_MOVED}{}", func("each(jobs, base)"));
    clean("a.go", &base, &same, &edit(&base), &edit(&same));
    let moved = format!("{LIMIT_MOVED}{}", func("startAll(jobs, base)"));
    conflicts("a.go", &base, &moved, &edit(&base));
}

#[test]
fn code_that_runs_by_itself_calls_the_helper() {
    for now in [
        "\ndeliver(item, users, label);\n",
        "\nexport const again = (item, users, label) => deliver(item, users, label);\n",
        "\nconst jobs = {\n  again(item, users, label) {\n    deliver(item, users, label);\n  },\n};\n",
    ] {
        ts_more_conflicts("", now);
    }
    let edit = |text: &str| swap_line(text, "start(j)", "start(j, 1)");
    for name in ["init()", "(b Jobs) String() string"] {
        let moved = format!("{LIMIT_MOVED}\nfunc {name} {{\n\tstartAll(jobs, base)\n}}\n");
        conflicts("a.go", LIMIT_BASE, &moved, &edit(LIMIT_BASE));
    }
}

#[test]
fn an_existing_function_reaches_the_helper_through_a_new_one() {
    let wrapper = "
function wrapped(item: Item, users: User[], label: string) {
  deliver(item, users, label);
}
";
    let calls = RESEND_CALLS.replace("deliver(", "wrapped(");
    ts_more_clean(RESEND, &format!("{RESEND}{wrapper}"));
    ts_more_conflicts(RESEND, &format!("{calls}{wrapper}"));
}

#[test]
fn a_renamed_function_calls_the_helper() {
    ts_more_conflicts(RESEND, &RESEND_CALLS.replace("resend", "sendAgain"));
    // The same for one that is a value.
    let value = "\nexport const resend = (users: User[]) => {\n  users.forEach(mail);\n};\n";
    ts_more_conflicts(value, &RESEND_CALLS.replace("resend", "sendAgain"));
}

#[test]
fn a_function_inside_an_existing_one_calls_the_helper() {
    for call in [
        "users.forEach(u => deliver(item, [u], label));",
        "function inner() {\n    deliver(item, users, label);\n  }\n  inner();",
    ] {
        let now = RESEND_CALLS.replace(CALL, call);
        assert_ne!(now, RESEND_CALLS);
        ts_more_conflicts(RESEND, &now);
    }
}

/// A class whose method `name` calls the helper.
fn ts_class(name: &str) -> String {
    format!(
        "
class Again {{
  {name}(item: Item, users: User[], label: string) {{
    deliver(item, users, label);
  }}
}}
"
    )
}

#[test]
fn a_class_calls_the_helper() {
    let makes = RESEND_CALLS.replace("deliver(", "new Again(");
    // A new class that nothing uses.
    ts_more_clean(RESEND, &format!("{RESEND}{}", ts_class("constructor")));
    ts_more_conflicts(RESEND, &format!("{makes}{}", ts_class("constructor")));
    // A class that was there: its new constructor runs wherever it is made.
    let was = "\nclass Again {\n  size = 0;\n}\n";
    ts_more_clean(was, &ts_class("again"));
    for name in ["constructor", "toString", "[Symbol.iterator]"] {
        ts_more_conflicts(was, &ts_class(name));
    }
}

#[test]
fn a_new_function_calls_the_helper_too() {
    let new = RESEND_CALLS.replace("resend", "sendAgain");
    ts_more_clean("", &new);
    ts_more_clean(RESEND, &format!("{RESEND}{new}"));
}

/// The review's example: the `else` loop goes into a helper.
const PY_BRANCHES: &str = "\
def total(rows, fast):
    begin(rows)
    if fast:
        out = [r.price for r in rows]
        for r in rows:
            sink(r.price)
    else:
        for row in rows:
            check(row)
            sink(row.price)
            note(row)
    end(rows)
";

const PY_EACH: &str = "

def each(rows):
    for row in rows:
        check(row)
        sink(row.price)
        note(row)
";

const TS_BRANCHES: &str = "\
export function total(rows: Row[], fast: boolean) {
  begin(rows);
  if (fast) {
    const out = rows.map(r => r.price);
    for (const r of rows) {
      push(out, r.price);
    }
  } else {
    for (const row of rows) {
      check(row);
      sink(row.price);
      note(row);
    }
  }
  end(rows);
}
";

const TS_EACH: &str = "
function each(rows: Row[]) {
  for (const row of rows) {
    check(row);
    sink(row.price);
    note(row);
  }
}
";

fn total(path: &str, body: &str) -> String {
    match path {
        "a.py" => format!("def total(rows, fast):\n    begin(rows)\n{body}    end(rows)\n{PY_EACH}"),
        _ => format!(
            "export function total(rows: Row[], fast: boolean) {{\n  begin(rows);\n{body}  end(rows);\n}}\n{TS_EACH}"
        ),
    }
}

fn count_too(text: &str) -> String {
    swap(text, "sink(row.price)", "sink(row.price * row.count)")
}

#[track_caller]
fn branches_conflict(path: &str, body: &str) {
    let base = if path == "a.py" { PY_BRANCHES } else { TS_BRANCHES };
    conflicts(path, base, &total(path, body), &count_too(base));
}

const PY_FAST: &str = "    if fast:\n        out = [r.price for r in rows]\n        for r in rows:\n            sink(r.price)\n";
const TS_FAST: &str = "  if (fast) {\n    const out = rows.map(r => r.price);\n    for (const r of rows) {\n      push(out, r.price);\n    }\n  }";

#[test]
fn a_call_in_the_branch_the_code_was_in() {
    let moved = total("a.py", &format!("{PY_FAST}    else:\n        each(rows)\n"));
    clean("a.py", PY_BRANCHES, &moved, &count_too(PY_BRANCHES), &count_too(&moved));
    let moved = total("a.ts", &format!("{TS_FAST} else {{\n    each(rows);\n  }}\n"));
    clean("a.ts", TS_BRANCHES, &moved, &count_too(TS_BRANCHES), &count_too(&moved));
}

#[test]
fn a_second_call_that_replaces_another_loop() {
    branches_conflict("a.py", "    if fast:\n        each(rows)\n    else:\n        each(rows)\n");
    branches_conflict("a.ts", "  if (fast) {\n    each(rows);\n  } else {\n    each(rows);\n  }\n");
    // By way of another new function.
    let wrapper = "\n\ndef quick(rows):\n    each(rows)\n";
    let body = "    if fast:\n        quick(rows)\n    else:\n        each(rows)\n";
    let moved = format!("{}{wrapper}", total("a.py", body));
    conflicts("a.py", PY_BRANCHES, &moved, &count_too(PY_BRANCHES));
}

#[test]
fn one_call_lifted_out_of_a_branch() {
    for body in [
        "    each(rows)\n",
        "    if fast:\n        each(rows)\n",
        "    if rows:\n        log(rows)\n    else:\n        each(rows)\n",
        "    fast = not fast\n    if fast:\n        log(rows)\n    else:\n        each(rows)\n",
        "    while fast:\n        each(rows)\n",
        "    fast or each(rows)\n",
    ] {
        branches_conflict("a.py", body);
    }
    for body in [
        "  each(rows);\n",
        "  if (fast) {\n    each(rows);\n  }\n",
        "  if (rows.length) {\n    log(rows);\n  } else {\n    each(rows);\n  }\n",
        "  fast ? log(rows) : each(rows);\n",
        "  fast || each(rows);\n",
        "  rows.forEach(() => each(rows));\n",
    ] {
        branches_conflict("a.ts", body);
    }
}

/// Code behind an early return, moved with or without that.
#[test]
fn an_early_exit_before_the_code() {
    let code = "    for row in rows:\n        check(row)\n        sink(row.price)\n        note(row)\n";
    let deeper = |text: &str| -> String { text.lines().map(|l| format!("    {l}\n")).collect() };
    let guard = "    if fast:\n        return\n";
    let head = "def total(rows, fast):\n    begin(rows)\n    if rows:\n";
    let base = format!("{head}{}{}    end(rows)\n", deeper(guard), deeper(code));
    let moved = |kept: &str, call: &str, params: &str, own: &str| {
        let kept = deeper(kept);
        format!("{head}{kept}        {call}\n    end(rows)\n\n\ndef each({params}):\n{own}{code}")
    };
    let other = count_too(&base);
    for good in [
        moved(guard, "each(rows)", "rows", ""),
        moved("", "each(rows, fast)", "rows, fast", guard),
    ] {
        clean("a.py", &base, &good, &other, &count_too(&good));
    }
    for bad in [
        moved("", "each(rows)", "rows", ""),
        moved("", "each(rows, not fast)", "rows, fast", guard),
        moved("", "each(rows, rows)", "rows, fast", guard),
        moved("    if not fast:\n        return\n", "each(rows)", "rows", ""),
    ] {
        conflicts("a.py", &base, &bad, &other);
    }
}

#[test]
fn an_early_exit_in_a_loop() {
    let base = "\
def total(groups):
    begin(groups)
    for rows in groups:
        if rows.last:
            return
        for row in rows:
            check(row)
            sink(row.price)
            note(row)
";
    let moved = |own: &str, kept: &str| {
        format!("def total(groups):\n    begin(groups)\n    for rows in groups:\n{kept}        each(rows)\n\n\ndef each(rows):\n{own}    for row in rows:\n        check(row)\n        sink(row.price)\n        note(row)\n")
    };
    let other = count_too(base);
    let good = moved("", "        if rows.last:\n            return\n");
    clean("a.py", base, &good, &other, &count_too(&good));
    // It only ends one turn of the loop there.
    let bad = moved("    if rows.last:\n        return\n", "");
    conflicts("a.py", base, &bad, &other);
}

#[test]
fn a_condition_that_the_helper_loosens() {
    for to in ["user.active >= 0", "!user.active", "user", "user.active || item"] {
        let moved = swap(TS_MOVED, "if (user.active) {", &format!("if ({to}) {{"));
        conflicts("a.ts", TS_BASE, &moved, &ts_edit("send(user.id);"));
    }
    // The other way round, `> 0` is dropped.
    let base = swap(TS_BASE, "user.active", "user.active > 0");
    conflicts("a.ts", &base, TS_MOVED, &swap_line(&base, SEND, "send(user.id);"));
}

#[test]
fn a_case_that_falls_through() {
    let code = "for (const row of rows) {\n  check(row);\n  sink(row.price);\n  note(row);\n}";
    let file = |stop: &str, value: &str, code: &str, end: &str| {
        format!("export function total(rows: Row[], kind: string) {{\n  switch (kind) {{\n    case 'a':\n      log(rows);\n{stop}    case '{value}':\n{code}\n      break;\n  }}\n}}\n{end}")
    };
    let stop = "      break;\n";
    let inline: Vec<String> = code.lines().map(|l| format!("      {l}")).collect();
    let base = file(stop, "b", &inline.join("\n"), "");
    let call = "      each(rows);";
    let good = file(stop, "b", call, TS_EACH);
    clean("a.ts", &base, &good, &count_too(&base), &count_too(&good));
    for bad in [file("", "b", call, TS_EACH), file(stop, "c", call, TS_EACH)] {
        conflicts("a.ts", &base, &bad, &count_too(&base));
    }
}
