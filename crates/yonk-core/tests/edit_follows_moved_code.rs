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
    // The rewritten line runs again after the edited one, for the next user.
    for to in [WITH_ITEM, "send(user, row);"] {
        conflicts("a.ts", &base, &moved, &swap_line(&base, SEND, to));
    }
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
    // Any decorator may cache the result or put the call off.
    let decorated = swap(&moved, "def first_state", "@everywhere\ndef first_state");
    conflicts("a.py", &base, &decorated, &edit(&base));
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
    let base = swap(TS_BASE, "log(user, item);", "log(user, users);");
    let moved = swap(&moved, "log(user, item);", "log(user, users);");
    let edit = |text: &str| swap_line(text, SEND, "send(user, users);");
    clean("a.ts", &base, &moved, &edit(&base), &edit(&moved));
    // Nothing says that `label` was a `string` in the old function.
    let other = swap_line(&base, SEND, "send(user, label);");
    conflicts("a.ts", &base, &moved, &other);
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

/// `text` with what follows the line `begin(..)` in its function put into an
/// `if`. The helper has the code less indented then, so git can't line it up.
fn nested(path: &str, text: &str) -> String {
    let (unit, open, close) = match path {
        "a.py" => ("    ", "if order.id:", ""),
        "a.go" => ("\t", "if order.ID > 0 {", "}"),
        _ => ("  ", "if (order.id) {", "}"),
    };
    let mut out = String::new();
    let mut inside = None;
    for line in text.lines() {
        if let Some(indent) = inside {
            let deep = line.strip_prefix(indent).is_some_and(|l| !l.is_empty());
            if deep {
                out.push_str(unit);
            } else {
                if !close.is_empty() {
                    out.push_str(&format!("{indent}{close}\n"));
                }
                inside = None;
            }
        }
        out.push_str(line);
        out.push('\n');
        if let Some((indent, _)) = line.split_once("begin(") {
            let indent = indent.trim_end_matches("this.");
            out.push_str(&format!("{indent}{open}\n"));
            inside = Some(indent);
        }
    }
    out
}

/// `base` with the line `from` replaced by `to` against each of `moved`.
#[track_caller]
fn all_conflict(path: &str, base: &str, moved: &[String], from: &str, to: &str) {
    let base = nested(path, base);
    for moved in moved {
        let moved = nested(path, moved);
        conflicts(path, &base, &moved, &swap_line(&base, from, to));
    }
}

/// The same edit follows the code into `moved`.
#[track_caller]
fn follows(path: &str, base: &str, moved: &str, from: &str, to: &str) {
    let (base, moved) = (nested(path, base), nested(path, moved));
    let want = swap_line(&moved, from, to);
    clean(path, &base, &moved, &swap_line(&base, from, to), &want);
}

const PY_SHIP: &str = "\
def ship(order):
    begin(order)
    check(order)
    if order.cancelled:
        note(order)
        return
    pack(order)
    tag(order)
    post(order)
    bill(order)
";

/// The guard is in `process` now. `rest`: what follows its call.
fn py_ship(call: &str, rest: &str) -> String {
    format!(
        "def ship(order):\n    begin(order)\n    {call}\n{rest}\n\ndef process(order):\n    check(order)\n    if order.cancelled:\n        note(order)\n        return\n    pack(order)\n    tag(order)\n"
    )
}

const PY_CANCELLED: &str = "if order.cancelled:";
const PY_ON_HOLD: &str = "if order.cancelled or order.on_hold:";
const PY_REST: &str = "    if order.cancelled: return\n    post(order)\n    bill(order)\n";

#[test]
fn python_a_condition_above_a_return_that_the_caller_repeats() {
    let moved = py_ship("process(order)", PY_REST);
    all_conflict(
        "a.py",
        PY_SHIP,
        std::slice::from_ref(&moved),
        PY_CANCELLED,
        PY_ON_HOLD,
    );
    // The caller asks again after the call, when `pack` may have changed it.
    let (pack, with_id) = ("pack(order)", "pack(order.id)");
    all_conflict("a.py", PY_SHIP, &[moved], pack, with_id);
    // Handed on, the guard ends both functions.
    let base = swap(PY_SHIP, "    post(order)\n    bill(order)\n", "");
    let moved = py_ship("return process(order)", "");
    follows("a.py", &base, &moved, pack, with_id);
    follows("a.py", &base, &moved, PY_CANCELLED, PY_ON_HOLD);
}

#[test]
fn ts_a_condition_above_a_return_that_the_caller_repeats() {
    let code = "  check(order);\n  if (order.cancelled) {\n    note(order);\n    return;\n  }\n  pack(order);\n  tag(order);\n";
    let file = |body: &str| {
        format!("export function ship(order: Order) {{\n  begin(order);\n{body}}}\n")
    };
    let helper = format!("\nfunction process(order: Order) {{\n{code}}}\n");
    let rest = "  post(order);\n  bill(order);\n";
    let (from, to) = (
        "if (order.cancelled) {",
        "if (order.cancelled || order.onHold) {",
    );
    let base = file(&format!("{code}{rest}"));
    let body = format!("  process(order);\n  if (order.cancelled) return;\n{rest}");
    let moved = format!("{}{helper}", file(&body));
    all_conflict("a.ts", &base, std::slice::from_ref(&moved), from, to);
    let (pack, with_id) = ("pack(order);", "pack(order.id);");
    all_conflict("a.ts", &base, &[moved], pack, with_id);
    let moved = format!("{}{helper}", file("  return process(order);\n"));
    follows("a.ts", &file(code), &moved, pack, with_id);
    follows("a.ts", &file(code), &moved, from, to);
}

#[test]
fn go_a_condition_above_a_return_that_the_caller_repeats() {
    let code = "\tcheck(order)\n\tif order.Cancelled {\n\t\tnote(order)\n\t\treturn nil\n\t}\n\tpack(order)\n\ttag(order)\n";
    let file = |body: &str| {
        format!("package a\n\nfunc Ship(order *Order) error {{\n\tbegin(order)\n{body}}}\n")
    };
    let helper = format!("\nfunc process(order *Order) error {{\n{code}\treturn nil\n}}\n");
    let rest = "\tpost(order)\n\treturn bill(order)\n";
    let (from, to) = (
        "if order.Cancelled {",
        "if order.Cancelled || order.OnHold {",
    );
    let base = file(&format!("{code}{rest}"));
    let body = format!("\tprocess(order)\n\tif done := order.Cancelled; done {{\n\t\treturn nil\n\t}}\n{rest}");
    let moved = format!("{}{helper}", file(&body));
    all_conflict("a.go", &base, std::slice::from_ref(&moved), from, to);
    let (pack, with_one) = ("pack(order)", "pack(order, 1)");
    all_conflict("a.go", &base, &[moved], pack, with_one);
    let base = file(&format!("{code}\treturn nil\n"));
    let moved = format!("{}{helper}", file("\treturn process(order)\n"));
    follows("a.go", &base, &moved, pack, with_one);
    follows("a.go", &base, &moved, from, to);
}

#[test]
fn a_variable_that_decides_whether_the_helper_returns() {
    let guard = "    stop = order.cancelled\n    if stop:\n";
    let edit = |text: &str| swap(text, "    if order.cancelled:\n", guard);
    let moved = edit(&py_ship("process(order)", PY_REST));
    let (from, to) = (
        "stop = order.cancelled",
        "stop = order.cancelled or order.on_hold",
    );
    all_conflict("a.py", &edit(PY_SHIP), &[moved], from, to);
}

/// The helper has a loop that the edited line can leave.
#[test]
fn a_loop_that_decides_whether_the_helper_returns() {
    let file = |loop_: &str| {
        let head = "def ship(order):\n    begin(order)\n";
        let base = format!("{head}{loop_}    post(order)\n    bill(order)\n");
        let caller = "    process(order)\n    if order.bad: return\n    post(order)\n    bill(order)\n";
        let moved = format!("{head}{caller}\n\ndef process(order):\n{loop_}");
        (base, moved)
    };
    let ends = |last: &str| {
        format!("    for row in order.rows:\n        check(row)\n        if row.bad:\n            {last}\n        pack(row)\n        log(row)\n")
    };
    let (base, moved) = file(&ends("return"));
    for (from, to) in [
        ("if row.bad:", "if row.bad or row.late:"),
        // These may decide what the next turn finds.
        ("check(row)", "check(row, 1)"),
        ("pack(row)", "pack(row, 1)"),
    ] {
        all_conflict("a.py", &base, std::slice::from_ref(&moved), from, to);
    }
    // Only the loop ends, which is all in the helper.
    for last in ["break", "continue"] {
        let (base, moved) = file(&ends(last));
        let good = swap(&moved, "    if order.bad: return\n", "");
        follows("a.py", &base, &good, "if row.bad:", "if row.bad or row.late:");
        // What the caller asks after the call is new.
        all_conflict("a.py", &base, &[moved], "if row.bad:", "if row.bad or row.late:");
        // But here it skips a `return` further down.
        let more = format!("{}        if row.last:\n            return\n", ends(last));
        let (base, moved) = file(&more);
        all_conflict("a.py", &base, &[moved], "if row.bad:", "if row.bad or row.late:");
    }
}

#[test]
fn a_condition_whose_exit_stayed_in_the_caller() {
    let code = "    check(order)\n    if order.cancelled:\n        note(order)\n        refund(order)\n";
    let head = "def ship(order):\n    begin(order)\n";
    let rest = "    post(order)\n    bill(order)\n";
    let helper = format!("\n\ndef drop(order):\n{code}");
    for exit in ["return", "raise Stop"] {
        let base = format!("{head}{code}        {exit}\n{rest}");
        let kept = format!("    drop(order)\n    if order.cancelled: {exit}\n");
        let moved = format!("{head}{kept}{rest}{helper}");
        all_conflict("a.py", &base, &[moved], PY_CANCELLED, PY_ON_HOLD);
    }
    // A branch that stayed, with a condition of its own now.
    let base = format!("{head}{code}    else:\n        pack(order)\n{rest}");
    let kept = "    drop(order)\n    if not order.cancelled: pack(order)\n";
    let moved = format!("{head}{kept}{rest}{helper}");
    all_conflict("a.py", &base, &[moved], PY_CANCELLED, PY_ON_HOLD);
    // The whole statement moved.
    let base = format!("{head}{code}    pack(order)\n{rest}");
    let moved = format!("{head}    drop(order)\n{rest}{helper}    pack(order)\n");
    follows("a.py", &base, &moved, PY_CANCELLED, PY_ON_HOLD);
}

#[test]
fn a_return_over_several_lines() {
    let code = "    check(order)\n    return build(\n        order.id,\n        order.name,\n        order.size,\n    )\n";
    let head = "def ship(order):\n    begin(order)\n";
    let base = format!("{head}{code}");
    let moved = |call: &str| format!("{head}{call}\n\ndef make(order):\n{code}");
    let (from, to) = ("order.name,", "order.name.upper(),");
    follows("a.py", &base, &moved("    return make(order)\n"), from, to);
    let looks = moved("    made = make(order)\n    return made if made.ok else None\n");
    let twice = moved("    return make(order)\n\n\ndef peek(order):\n    return make(order).ok\n");
    all_conflict("a.py", &base, &[looks, twice], from, to);
}

#[test]
fn an_async_helper_that_the_caller_does_not_await() {
    let code = "    check(order)\n    pack(order)\n    log(order)\n";
    let head = "async def ship(order):\n    begin(order)\n";
    let rest = "    post(order)\n    bill(order)\n";
    let file = |call: &str, rest: &str| {
        format!("{head}    {call}\n{rest}\n\nasync def process(order):\n{code}")
    };
    let (from, to) = ("pack(order)", "pack(order.id)");
    let base = format!("{head}{code}{rest}");
    follows("a.py", &base, &file("await process(order)", rest), from, to);
    let loose = [
        "process(order)",
        "asyncio.create_task(process(order))",
        "await asyncio.gather(process(order), ping(order))",
    ];
    all_conflict("a.py", &base, &loose.map(|c| file(c, rest)), from, to);
    let base = format!("{head}{code}");
    all_conflict("a.py", &base, &[file("return process(order)", "")], from, to);

    let code = "  check(order);\n  pack(order);\n  log(order);\n";
    let rest = "  post(order);\n  bill(order);\n";
    let file = |kind: &str, call: &str| {
        let head = format!("export {kind}function ship(order: Order) {{\n  begin(order);\n");
        let helper = format!("\nasync function process(order: Order) {{\n{code}}}\n");
        match call {
            "" => format!("{head}{code}{rest}}}\n"),
            _ => format!("{head}  {call}\n{rest}}}\n{helper}"),
        }
    };
    let (from, to) = ("pack(order);", "pack(order.id);");
    let base = file("async ", "");
    follows("a.ts", &base, &file("async ", "await process(order);"), from, to);
    let loose = [
        "process(order);",
        "void process(order);",
        "await Promise.all([process(order), ping(order)]);",
        "const job = process(order);",
    ];
    all_conflict("a.ts", &base, &loose.map(|c| file("async ", c)), from, to);
    let moved = file("", "void process(order);");
    all_conflict("a.ts", &file("", ""), &[moved], from, to);
}

#[test]
fn a_decorated_helper() {
    let code = "    check(order)\n    pack(order)\n    log(order)\n";
    let head = "def ship(order):\n    begin(order)\n";
    let base = format!("{head}{code}    post(order)\n");
    let file = |decorator: &str| {
        format!("{head}    process(order)\n    post(order)\n\n\n{decorator}def process(order):\n{code}")
    };
    // The value `None` says nothing about a name: no argument is asked for.
    let (from, to) = ("pack(order)", "pack(None)");
    follows("a.py", &base, &file(""), from, to);
    let decorators = ["@functools.cache\n", "@lru_cache(maxsize=None)\n# Slow.\n"];
    all_conflict("a.py", &base, &decorators.map(file), from, to);

    let code = "    this.check();\n    this.pack();\n    this.log();\n";
    let head = "class Order {\n  ship() {\n    this.begin();\n";
    let base = format!("{head}{code}    this.post();\n  }}\n}}\n");
    let file = |decorator: &str| {
        format!("{head}    this.process();\n    this.post();\n  }}\n\n{decorator}  process() {{\n{code}  }}\n}}\n")
    };
    let (from, to) = ("this.pack();", "this.pack(1);");
    follows("a.ts", &base, &file(""), from, to);
    let decorators = ["  @memoize()\n", "  @memo\n  // Slow.\n", "  @memo "];
    all_conflict("a.ts", &base, &decorators.map(file), from, to);
}

#[test]
fn a_generator_that_the_caller_does_not_hand_on() {
    let code = "    check(order)\n    pack(order)\n    yield order\n    log(order)\n";
    let head = "def ship(order):\n    begin(order)\n";
    let base = format!("{head}{code}    post(order)\n    bill(order)\n");
    let moved = format!("{head}    process(order)\n    post(order)\n    bill(order)\n\n\ndef process(order):\n{code}");
    all_conflict("a.py", &base, &[moved], "pack(order)", "pack(order.id)");
}

#[test]
fn go_a_defer_in_the_moved_code() {
    let file = |code: &str| {
        let head = "package a\n\nfunc Ship(order *Order) {\n\tbegin(order)\n";
        let rest = "\tpost(order)\n\tbill(order)\n}\n";
        let base = format!("{head}{code}{rest}");
        let moved = format!("{head}\tprocess(order)\n{rest}\nfunc process(order *Order) {{\n{code}}}\n");
        (base, moved)
    };
    let (base, moved) = file("\tcheck(order)\n\tdefer unlock(order)\n\tpack(order)\n\tlog(order)\n");
    for (from, to) in [
        ("defer unlock(order)", "defer unlock(order.ID)"),
        ("pack(order)", "pack(order.ID)"),
    ] {
        all_conflict("a.go", &base, std::slice::from_ref(&moved), from, to);
    }
    let (base, moved) = file("\tcheck(order)\n\tdefer func() {\n\t\topen(order)\n\t\tunlock(order)\n\t}()\n\tpack(order)\n");
    all_conflict("a.go", &base, &[moved], "unlock(order)", "unlock(order.ID)");
    // It runs when the closure returns, wherever that is.
    let (base, moved) = file("\tcheck(order)\n\teach(func() {\n\t\tdefer unlock(order)\n\t\topen(order)\n\t})\n\tpack(order)\n");
    follows("a.go", &base, &moved, "open(order)", "open(order.ID)");
}

#[test]
fn a_call_on_the_other_side_of_a_statement() {
    let code = "    check(order)\n    pack(order)\n    log(order)\n";
    let head = "def ship(order):\n    begin(order)\n    open(order)\n";
    let base = format!("{head}{code}    order.total = 0\n    post(order)\n    bill(order)\n");
    let file = |body: &str, own: &str| {
        format!("def ship(order):\n{body}\n\ndef process(order):\n{own}{code}")
    };
    let (from, to) = ("pack(order)", "pack(order.id)");
    let rest = "    order.total = 0\n    post(order)\n    bill(order)\n";
    let good = file(&format!("    begin(order)\n    open(order)\n    process(order)\n{rest}"), "");
    follows("a.py", &base, &good, from, to);
    let bad = [
        // Behind one, two or all of what it came before.
        file("    begin(order)\n    open(order)\n    order.total = 0\n    process(order)\n    post(order)\n    bill(order)\n", ""),
        file("    begin(order)\n    open(order)\n    order.total = 0\n    post(order)\n    process(order)\n    bill(order)\n", ""),
        file(&format!("    begin(order)\n    open(order)\n{rest}    process(order)\n"), ""),
        // The same call, written another way.
        file("    begin(order)\n    open(order)\n    done = post(order)\n    process(order)\n    order.total = 0\n    bill(order)\n", ""),
        file("    begin(order)\n    open(order)\n    order.total = zero()\n    process(order)\n    post(order)\n    bill(order)\n", ""),
        file("    begin(order)\n    open(order)\n    self.post(order)\n    process(order)\n    order.total = 0\n    bill(order)\n", ""),
        // In the helper, above the code.
        file("    begin(order)\n    open(order)\n    process(order)\n    order.total = 0\n    bill(order)\n", "    post(order)\n"),
        // Before what it came after.
        file(&format!("    begin(order)\n    process(order)\n    open(order)\n{rest}"), ""),
    ];
    all_conflict("a.py", &base, &bad, from, to);

    let code = "  check(order);\n  pack(order);\n  log(order);\n";
    let base = format!("export function ship(order: Order) {{\n  begin(order);\n{code}  post(order);\n  bill(order);\n}}\n");
    let moved = format!("export function ship(order: Order) {{\n  begin(order);\n  post(order);\n  process(order);\n  bill(order);\n}}\n\nfunction process(order: Order) {{\n{code}}}\n");
    all_conflict("a.ts", &base, &[moved], "pack(order);", "pack(order.id);");

    let code = "\tcheck(order)\n\tpack(order)\n\tlog(order)\n";
    let base = format!("package a\n\nfunc Ship(order *Order) {{\n\tbegin(order)\n{code}\tpost(order)\n\tbill(order)\n}}\n");
    let moved = format!("package a\n\nfunc Ship(order *Order) {{\n\tbegin(order)\n\tpost(order)\n\tprocess(order)\n\tbill(order)\n}}\n\nfunc process(order *Order) {{\n{code}}}\n");
    all_conflict("a.go", &base, &[moved], "pack(order)", "pack(order.ID)");
}

#[test]
fn a_variable_whose_condition_stayed_in_the_caller() {
    let code = "    check(order)\n    stop = order.cancelled\n    note(order)\n";
    let head = "def ship(order):\n    begin(order)\n";
    let rest = "        return\n    post(order)\n    bill(order)\n";
    let base = format!("{head}{code}    if stop:\n{rest}");
    let moved = |kept: &str, end: &str| {
        format!("{head}{kept}{rest}\n\ndef process(order):\n{code}{end}")
    };
    let (from, to) = (
        "stop = order.cancelled",
        "stop = order.cancelled or order.on_hold",
    );
    let own = "    process(order)\n    if order.cancelled:\n";
    let bad = [moved(own, ""), moved(own, "    return stop\n"), moved(own, "    log(stop)\n")];
    all_conflict("a.py", &base, &bad, from, to);
}

#[test]
fn a_variable_that_the_caller_still_counts_up() {
    let code = "    check(order)\n    size = order.size\n    note(order)\n";
    let head = "def ship(order):\n    begin(order)\n";
    let base = format!("{head}{code}    size += 1\n    post(order)\n");
    let kept = "    process(order)\n    left = order.size + 1\n    post(order)\n";
    let moved = format!("{head}{kept}\n\ndef process(order):\n{code}");
    let (from, to) = ("size = order.size", "size = order.size * 2");
    all_conflict("a.py", &base, &[moved], from, to);
}

#[test]
fn ts_a_generator_without_a_yield() {
    let code = "  check(order);\n  pack(order);\n  log(order);\n";
    let head = "export function ship(order: Order) {\n  begin(order);\n";
    let base = format!("{head}{code}  post(order);\n}}\n");
    let moved = format!("{head}  process(order);\n  post(order);\n}}\n\nfunction* process(order: Order) {{\n{code}}}\n");
    all_conflict("a.ts", &base, &[moved], "pack(order);", "pack(order.id);");
}

/// `ship` with `code` in it, and with `code` in the helper `process`: `kept`
/// is what `ship` has in its place, `rest` what follows, `end` the helper's
/// last lines.
fn py_split(first: &str, code: &str, rest: &str, kept: &str, end: &str) -> [String; 2] {
    let head = format!("def ship(order, rows):\n    begin(order)\n{first}");
    [
        format!("{head}{code}{rest}"),
        format!("{head}{kept}{rest}\n\ndef process(order, rows):\n{first}{code}{end}"),
    ]
}

const PY_FLAG: &str = "    check(order)\n    held = False\n    if order.cancelled:\n        held = True\n    pack(order)\n";

#[test]
fn python_a_flag_that_the_caller_works_out_again() {
    let rest = "    if held:\n        return\n    post(order)\n";
    let own = "    process(order, rows)\n    held = order.cancelled\n";
    let got = "    held = process(order, rows)\n";
    let back = "    return held\n";
    let (from, to) = (PY_CANCELLED, PY_ON_HOLD);
    let [base, good] = py_split("", PY_FLAG, rest, got, back);
    follows("a.py", &base, &good, from, to);
    let bad = [
        py_split("", PY_FLAG, rest, own, ""),
        py_split("", PY_FLAG, rest, own, back),
        // Not the result alone, or not only the result.
        py_split("", PY_FLAG, rest, "    held = not process(order, rows)\n", back),
        py_split("", PY_FLAG, rest, "    held = process(order, rows)\n    held = order.cancelled\n", back),
        // The helper hands back something else.
        py_split("", PY_FLAG, rest, got, "    held = order.cancelled\n    return held\n"),
        py_split("", PY_FLAG, rest, got, "    return order.cancelled\n"),
        py_split("", PY_FLAG, rest, got, "    if rows:\n        return held\n"),
    ]
    .map(|[_, moved]| moved);
    all_conflict("a.py", &base, &bad, from, to);
    // The flag is gone from the old function.
    let [_, moved] = py_split("", PY_FLAG, "", "    process(order, rows)\n    if order.cancelled:\n        return\n    post(order)\n", "");
    all_conflict("a.py", &base, &[moved], from, to);
}

#[test]
fn ts_a_flag_that_the_caller_works_out_again() {
    let code = "  check(order);\n  let held = false;\n  if (order.cancelled) {\n    held = true;\n  }\n  pack(order);\n";
    let rest = "  if (held) return;\n  post(order);\n}\n";
    let head = "export function ship(order: Order) {\n  begin(order);\n";
    let base = format!("{head}{code}{rest}");
    let moved = |kept: &str| {
        format!("{head}{kept}{rest}\nfunction process(order: Order) {{\n{code}  return held;\n}}\n")
    };
    let (from, to) = ("if (order.cancelled) {", "if (order.cancelled || order.onHold) {");
    follows("a.ts", &base, &moved("  const held = process(order);\n"), from, to);
    let own = moved("  process(order);\n  const held = order.cancelled;\n");
    all_conflict("a.ts", &base, &[own], from, to);
}

#[test]
fn go_a_flag_that_the_caller_works_out_again() {
    let code = "\tcheck(order)\n\theld := false\n\tif order.Cancelled {\n\t\theld = true\n\t}\n\tpack(order)\n";
    let rest = "\tif held {\n\t\treturn\n\t}\n\tpost(order)\n}\n";
    let head = "package a\n\nfunc Ship(order *Order) {\n\tbegin(order)\n";
    let base = format!("{head}{code}{rest}");
    let moved = |kept: &str| {
        format!("{head}{kept}{rest}\nfunc process(order *Order) bool {{\n{code}\treturn held\n}}\n")
    };
    let (from, to) = ("if order.Cancelled {", "if order.Cancelled || order.OnHold {");
    follows("a.go", &base, &moved("\theld := process(order)\n"), from, to);
    let own = moved("\tprocess(order)\n\theld := order.Cancelled\n");
    all_conflict("a.go", &base, &[own], from, to);
}

#[test]
fn a_counter_or_a_value_that_the_caller_works_out_again() {
    let count = "    count = 0\n    for row in rows:\n        if row.ok:\n            count += 1\n        note(row)\n";
    let price = "    check(order)\n    price = order.price\n    tax = price * 2\n    note(order)\n";
    for (code, name, own, from, to) in [
        (count, "count", "len([r for r in rows if r.ok])", "if row.ok:", "if row.ok and row.size:"),
        // By way of another variable.
        (price, "tax", "order.price * 2", "price = order.price", "price = order.price + order.fee"),
    ] {
        let rest = format!("    bill({name})\n    post(order)\n");
        let back = format!("    return {name}\n");
        let split = |kept: &str| py_split("", code, &rest, kept, &back);
        let [base, good] = split(&format!("    {name} = process(order, rows)\n"));
        follows("a.py", &base, &good, from, to);
        let [_, bad] = split(&format!("    process(order, rows)\n    {name} = {own}\n"));
        all_conflict("a.py", &base, &[bad], from, to);
    }
}

#[test]
fn a_list_that_the_caller_fills_again() {
    let first = "    done = []\n";
    let code = "    for row in rows:\n        if row.ok:\n            done.append(row)\n        note(row)\n";
    let rest = "    post(done)\n    bill(order)\n";
    let (from, to) = ("if row.ok:", "if row.ok and row.size:");
    let [base, own] = py_split(first, code, rest, "    process(order, rows)\n", "");
    let again = "    process(order, rows)\n    done.extend(r for r in rows if r.ok)\n";
    let [_, again] = py_split(first, code, rest, again, "");
    all_conflict("a.py", &base, &[own, again], from, to);
    // The very same list.
    let head = "def ship(order, rows):\n    begin(order)\n    done = []\n";
    let good = format!("{head}    process(rows, done)\n{rest}\n\ndef process(rows, done):\n{code}");
    follows("a.py", &base, &good, from, to);

    let code = "  for (const row of rows) {\n    if (row.ok) {\n      done.push(row);\n    }\n    note(row);\n  }\n";
    let head = "export function ship(rows: Row[]) {\n  begin(rows);\n";
    let rest = "  post(done);\n  bill(rows);\n}\n";
    let base = format!("{head}  const done = [];\n{code}{rest}");
    let kept = "  process(rows);\n  const done = rows.filter(r => r.ok);\n";
    let own = format!("{head}{kept}{rest}\nfunction process(rows: Row[]) {{\n  const done = [];\n{code}}}\n");
    all_conflict("a.ts", &base, &[own], "if (row.ok) {", "if (row.ok && row.size) {");
}

#[test]
fn an_attribute_that_the_caller_works_out_again() {
    let code = "    check(order)\n    if order.cancelled:\n        order.held = True\n    pack(order)\n";
    let (from, to) = (PY_CANCELLED, PY_ON_HOLD);
    let call = "    process(order, rows)\n";
    let [base, _] = py_split("", code, "    if order.held:\n        return\n    post(order)\n", call, "");
    let bad = ["order.cancelled", "order.held"].map(|own| {
        let rest = format!("    if {own}:\n        return\n    post(order)\n");
        py_split("", code, &rest, call, "")[1].clone()
    });
    all_conflict("a.py", &base, &bad, from, to);
    // Nobody looks at it later on.
    let [base, good] = py_split("", code, "    post(order)\n    bill(order)\n", call, "");
    follows("a.py", &base, &good, from, to);
}

#[test]
fn go_a_field_set_on_a_copy() {
    let code = "\tcheck(1)\n\tif stop(1) {\n\t\torder.Held = true\n\t}\n\tpack(2)\n";
    let file = |of: &str| {
        let head = format!("package a\n\nfunc Ship(order {of}) {{\n\tbegin(order)\n");
        let rest = "\tpost(order)\n\tbill(3)\n}\n";
        let helper = format!("\nfunc process(order {of}) {{\n{code}}}\n");
        (format!("{head}{code}{rest}"), format!("{head}\tprocess(order)\n{rest}{helper}"))
    };
    // The edit itself has nothing to do with the copy.
    let (from, to) = ("if stop(1) {", "if stop(2) {");
    let (base, moved) = file("*Order");
    follows("a.go", &base, &moved, from, to);
    let (base, moved) = file("Order");
    all_conflict("a.go", &base, &[moved], from, to);
}

#[test]
fn a_line_after_the_code_that_the_caller_rewrote() {
    // `mark` may set what `is_marked` asks for.
    let code = "    check(order)\n    if order.cancelled:\n        mark(order)\n    pack(order)\n";
    let [base, _] = py_split("", code, "    if is_marked(order):\n        return\n    post(order)\n", "", "");
    let rest = "    if order.cancelled: return\n    post(order)\n";
    let [_, bad] = py_split("", code, rest, "    process(order, rows)\n", "");
    all_conflict("a.py", &base, &[bad], PY_CANCELLED, PY_ON_HOLD);
}

/// A file in the language of `path`: `ship` with the lines `body` and, unless
/// `own` is empty, the helper `process` with the lines `own`.
fn reads(path: &str, body: &[&str], own: &[&str]) -> String {
    let (unit, head, open, end) = match path {
        "a.py" => ("    ", "", ["def ship(order):", "def process(order):"], ""),
        "a.go" => (
            "\t",
            "package a\n\n",
            [
                "func Ship(order *Order) int {",
                "func process(order *Order) int {",
            ],
            "}\n",
        ),
        _ => (
            "  ",
            "",
            [
                "export function ship(order: Order) {",
                "function process(order: Order) {",
            ],
            "}\n",
        ),
    };
    let function = |open: &str, lines: &[&str]| {
        let lines: String = lines.iter().map(|l| format!("{unit}{l}\n")).collect();
        format!("{open}\n{lines}{end}")
    };
    let [ship, process] = open;
    let mut text = format!("{head}{}", function(ship, body));
    if !own.is_empty() {
        text.push('\n');
        text.push_str(&function(process, own));
    }
    // TypeScript and Python have the same statements here, but for the `;`.
    match path {
        "a.ts" => text
            .lines()
            .map(|l| match l.ends_with(['{', '}', ';']) || l.is_empty() {
                true => format!("{l}\n"),
                false => format!("{l};\n"),
            })
            .collect(),
        _ => text,
    }
}

/// How each language writes `total = order.total`.
const READS: [(&str, &str); 3] = [
    ("a.py", "total = order.total"),
    ("a.ts", "let total = order.total"),
    ("a.go", "total := order.total"),
];

/// The edit of the tests below. It may change `order`, and nothing shows it.
fn pack_edit(path: &str) -> (&'static str, &'static str) {
    match path {
        "a.ts" => ("pack(order);", "pack(order, order.fee);"),
        _ => ("pack(order)", "pack(order, order.fee)"),
    }
}

/// The code that moves.
const CODE: [&str; 3] = ["check(order)", "pack(order)", "tag(order)"];

/// The lines of `parts`, one after the other.
fn lines<'a>(parts: &[&[&'a str]]) -> Vec<&'a str> {
    parts.concat()
}

/// Base and a mover: `total` is read before the code, and `kept` stands
/// between `begin` and what follows, `own` in the helper.
fn read_before(path: &str, read: &str, kept: &[&str], own: &[&str]) -> [String; 2] {
    let rest = ["post(total)", "bill(order)"];
    [
        reads(path, &lines(&[&["begin(order)", read], &CODE, &rest]), &[]),
        reads(path, &lines(&[&["begin(order)"], kept, &rest]), own),
    ]
}

#[track_caller]
fn read_before_conflicts(path: &str, read: &str, kept: &[&str], own: &[&str]) {
    let [base, moved] = read_before(path, read, kept, own);
    let (from, to) = pack_edit(path);
    all_conflict(path, &base, &[moved], from, to);
}

#[test]
fn a_read_that_stays_ahead_of_the_call() {
    for (path, read) in READS {
        let (from, to) = pack_edit(path);
        let [base, good] = read_before(path, read, &[read, "process(order)"], &CODE);
        follows(path, &base, &good, from, to);
        // With what the helper is free to add at its end.
        let own = lines(&[&CODE, &["return 1"]]);
        let [base, good] = read_before(path, read, &[read, "process(order)"], &own);
        follows(path, &base, &good, from, to);
    }
}

#[test]
fn a_read_moved_below_the_call_with_a_copy_in_the_helper() {
    for (path, read) in READS {
        let own = lines(&[&[read], &CODE]);
        read_before_conflicts(path, read, &["process(order)", read], &own);
    }
}

#[test]
fn a_second_read_after_the_call() {
    for (path, read) in READS {
        let again = read.replace("let ", "").replace(":=", "=");
        read_before_conflicts(path, read, &[read, "process(order)", &again], &CODE);
        // Under a name of its own, and on the line of the call.
        read_before_conflicts(path, read, &[read, "process(order)", "note(order.total)"], &CODE);
        read_before_conflicts(path, read, &[read, "process(order); note(order.total)"], &CODE);
    }
    let guard = [
        ("a.py", "if order.total: return"),
        ("a.ts", "if (order.total) return"),
        ("a.go", "if order.total > 0 { return 0 }"),
    ];
    for ((path, read), (_, guard)) in READS.into_iter().zip(guard) {
        read_before_conflicts(path, read, &[read, "process(order)", guard], &CODE);
    }
}

#[test]
fn a_read_moved_above_the_call_with_a_copy_in_the_helper() {
    for (path, read) in READS {
        let rest = [read, "post(total)", "bill(order)"];
        let base = reads(path, &lines(&[&["begin(order)"], &CODE, &rest]), &[]);
        let kept = ["begin(order)", read, "process(order)", "post(total)", "bill(order)"];
        let moved = reads(path, &kept, &lines(&[&CODE, &[read]]));
        let (from, to) = pack_edit(path);
        all_conflict(path, &base, &[moved], from, to);
    }
}

#[test]
fn a_read_that_the_helper_does_and_hands_back() {
    for (path, read) in READS {
        let call = read.replace("order.total", "process(order)");
        let own = lines(&[&CODE, &["return order.total"]]);
        read_before_conflicts(path, read, &[&call], &own);
        // By way of a variable that has it too late.
        let own = lines(&[&CODE, &[read, "return total"]]);
        read_before_conflicts(path, read, &[&call], &own);
        // Read in time, it is what the old function had.
        let own = lines(&[&[read], &CODE, &["return total"]]);
        let [base, good] = read_before(path, read, &[&call], &own);
        let (from, to) = pack_edit(path);
        follows(path, &base, &good, from, to);
    }
}

#[test]
fn a_read_in_the_statement_of_the_call() {
    for (path, read) in READS {
        let own = lines(&[&CODE, &["return 1"]]);
        read_before_conflicts(path, read, &[read, "note(process(order), order.total)"], &own);
    }
    let two = "const done = process(order), last = order.total";
    let (path, read) = READS[1];
    read_before_conflicts(path, read, &[read, two], &CODE);
}

#[test]
fn a_read_above_the_call_in_its_loop() {
    let code = "        check(row)\n        pack(row)\n        tag(row)\n";
    let head = "def ship(order):\n    begin(order)\n    for row in order.rows:\n";
    let base = format!("{head}{code}    bill(order)\n");
    let helper = |first: &str| {
        format!("\ndef process(row):\n{first}    check(row)\n    pack(row)\n    tag(row)\n")
    };
    let moved = |above: &str, first: &str| {
        format!("{head}{above}        process(row)\n    bill(order)\n{}", helper(first))
    };
    let (from, to) = ("pack(row)", "pack(row, row.fee)");
    follows("a.py", &base, &moved("", ""), from, to);
    let bad = [
        moved("        note(order.total)\n", ""),
        // The helper's own lines run once more for each row as well.
        moved("", "    note(row.total)\n"),
    ];
    all_conflict("a.py", &base, &bad, from, to);

    // A read that stood above the loop is in it now, here or in the helper.
    let read = "    total = order.total\n";
    let head = "def ship(order):\n    begin(order)\n";
    let each = "    for row in order.rows:\n";
    let rest = "    post(total)\n    bill(order)\n";
    let base = format!("{head}{read}{each}{code}{rest}");
    let call = "        process(row)\n";
    let good = format!("{head}{read}{each}{call}{rest}{}", helper(""));
    follows("a.py", &base, &good, from, to);
    let inside = format!("{head}{each}    {read}{call}{rest}{}", helper(""));
    let own = format!("{each}        seen(order.total)\n{code}");
    let own = format!("{head}{read}    process(order)\n{rest}\ndef process(order):\n{own}");
    all_conflict("a.py", &base, &[inside, own], from, to);
}

#[test]
fn a_second_read_in_the_helper() {
    for (path, read) in READS {
        let own = lines(&[&CODE, &[read, "log(total)"]]);
        read_before_conflicts(path, read, &[read, "process(order)"], &own);
    }
}

#[test]
fn a_value_that_the_caller_now_reads_through_another_one() {
    // `total` is the list itself now, which `pack` can change.
    let base = ["begin(order)", "rows = list(order.rows)", "total = rows"];
    let kept = ["begin(order)", "rows = order.rows", "total = rows", "process(order)"];
    let rest = ["post(total)", "bill(order)"];
    let base = reads("a.py", &lines(&[&base, &CODE, &rest]), &[]);
    let moved = reads("a.py", &lines(&[&kept, &rest]), &CODE);
    let (from, to) = pack_edit("a.py");
    all_conflict("a.py", &base, &[moved], from, to);
}

#[test]
fn a_new_closure_or_defer_that_reads_after_the_call() {
    let late = [
        ("a.py", "later(lambda: note(order.total))"),
        ("a.ts", "later(() => note(order.total))"),
        ("a.go", "defer func() { note(order.total) }()"),
    ];
    for ((path, read), (_, late)) in READS.into_iter().zip(late) {
        read_before_conflicts(path, read, &[read, late, "process(order)"], &CODE);
    }
}

#[test]
fn a_value_that_the_helper_sets_in_another_way() {
    let read = "rows = list(order.rows)";
    let after = ["post(rows)"];
    let base = ["begin(order)", read, "check(order)", "pack(order)", "tag(order)"];
    let base = reads("a.py", &lines(&[&base, &after, &["bill(order)"]]), &[]);
    let (from, to) = pack_edit("a.py");
    let kept = ["begin(order)", "process(order)", "bill(order)"];
    let own = |read| reads("a.py", &kept, &lines(&[&[read], &CODE, &after]));
    follows("a.py", &base, &own(read), from, to);
    // The list itself, which `pack` can change, here or by way of the call.
    let given = ["begin(order)", "process(order, order.rows)", "bill(order)"];
    let given = reads("a.py", &given, &lines(&[&CODE, &after]));
    let given = swap(&given, "process(order):", "process(order, rows):");
    for bad in [own("rows = order.rows"), given] {
        all_conflict("a.py", &base, &[bad], from, to);
    }
}

#[test]
fn ts_an_argument_that_is_only_asserted_to_be_there() {
    let base = reads(
        "a.ts",
        &lines(&[&["begin(order)", "const info = find(order)"], &CODE, &["log(info)", "bill(order)"]]),
        &[],
    );
    let moved = |arg: &str| {
        let call = format!("process(order, {arg})");
        let kept = ["begin(order)", "const info = find(order)", &call, "bill(order)"];
        let moved = reads("a.ts", &kept, &lines(&[&CODE, &["log(info)"]]));
        swap(&moved, "process(order: Order)", "process(order: Order, info: Info)")
    };
    let (from, to) = pack_edit("a.ts");
    follows("a.ts", &base, &moved("info!"), from, to);
    all_conflict("a.ts", &base, &[moved("order.info!")], from, to);
}

#[test]
fn a_value_set_twice_of_which_one_moved_along() {
    let (list, copy) = ("rows = order.rows", "rows = list(order.rows)");
    let (from, to) = pack_edit("a.py");
    let rest = ["post(rows)", "bill(order)"];
    let base = reads("a.py", &lines(&[&["begin(order)", list, copy], &CODE, &rest]), &[]);
    let moved = |kept: &[&str], own: &[&str]| {
        let kept = lines(&[&["begin(order)"], kept, &["process(order)"], &rest]);
        reads("a.py", &kept, &lines(&[own, &CODE]))
    };
    follows("a.py", &base, &moved(&[list, copy], &[]), from, to);
    // `rows` is the list itself in the old function now.
    all_conflict("a.py", &base, &[moved(&[list], &[copy])], from, to);
}

/// `ship`, whose loop is in `process` when `moved`. `params`: those of `ship`
/// and of `process`; `code`: the loop, unindented; `rest`: what else `ship`
/// does first.
fn typed(path: &str, params: [&str; 2], rest: &str, code: &str, moved: bool) -> String {
    let (unit, open, close) = match path {
        "a.py" => ("    ", ":", ""),
        "a.go" => ("\t", " {", "}\n"),
        _ => ("  ", " {", "}\n"),
    };
    let word = match path {
        "a.py" => "def",
        "a.go" => "func",
        _ => "function",
    };
    let names = |list: &str| -> String {
        let name = |p: &str| p.trim().split([' ', ':', '?']).next().unwrap().to_owned();
        list.split(", ").map(name).collect::<Vec<_>>().join(", ")
    };
    let put = |code: &str, by: usize| -> String {
        let line = |l: &str| format!("{}{l}\n", unit.repeat(by));
        code.lines().map(line).collect()
    };
    let guard = match path {
        "a.py" => "if len(rows) > 0:",
        "a.go" => "if len(rows) > 0 {",
        _ => "if (rows.length) {",
    };
    let inner = if moved {
        put(&format!("process({})", names(params[1])), 2)
    } else {
        put(code, 2)
    };
    let end = put(close.trim_end(), usize::from(!close.is_empty()));
    let end = if close.is_empty() { String::new() } else { end };
    let mut out = format!(
        "{word} ship({}){open}\n{}{}{inner}{end}{}{close}",
        params[0],
        put(rest, 1),
        put(guard, 1),
        put("done(rows)", 1),
    );
    if moved {
        out += &format!("\n{word} process({}){open}\n{}{close}", params[1], put(code, 1));
    }
    if path == "a.go" {
        out = format!("package a\n\n{out}");
    }
    out
}

const GO_ROWS: &str = "for _, row := range rows {\n\tcheck(row)\n\tlog(row, order)\n\tpack(row)\n\ttag(row)\n}";
const TS_ROWS: &str =
    "for (const row of rows) {\n  check(row);\n  log(row, order);\n  pack(row);\n  tag(row);\n}";
const PY_ROWS: &str =
    "for row in rows:\n    check(row)\n    log(row, order)\n    pack(row)\n    tag(row)";

#[track_caller]
fn typed_conflicts(path: &str, params: [&str; 2], code: &str, from: &str, to: &str) {
    let base = typed(path, params, "", code, false);
    let moved = typed(path, params, "", code, true);
    conflicts(path, &base, &moved, &swap_line(&base, from, to));
}

#[track_caller]
fn typed_clean(path: &str, params: [&str; 2], code: &str, from: &str, to: &str) {
    let base = typed(path, params, "", code, false);
    let moved = typed(path, params, "", code, true);
    let want = swap_line(&moved, from, to);
    clean(path, &base, &moved, &swap_line(&base, from, to), &want);
}

#[test]
fn go_a_parameter_of_another_type() {
    const ORDER: &str = "order *Order, rows []int";
    let used = &GO_ROWS.replace("pack(row)", "pack(row, order)");
    let is_nil = "pack(row, order == nil)";
    typed_clean("a.go", [ORDER; 2], GO_ROWS, "pack(row)", is_nil);
    typed_clean("a.go", [ORDER; 2], used, "pack(row, order)", is_nil);
    // A nil `*Order` in an interface is not nil.
    for other in ["order Named, rows []int", "order any, rows []int"] {
        typed_conflicts("a.go", [ORDER, other], GO_ROWS, "pack(row)", is_nil);
        typed_conflicts("a.go", [ORDER, other], used, "pack(row, order)", is_nil);
        // The edit takes the name away.
        typed_conflicts("a.go", [ORDER, other], used, "pack(row, order)", "pack(row)");
        // An edit that uses no such parameter doesn't care.
        typed_clean("a.go", [ORDER, other], GO_ROWS, "pack(row)", "pack(row, 1)");
    }
    let writers = [
        "order http.ResponseWriter, rows []int",
        "order io.Writer, rows []int",
    ];
    typed_conflicts("a.go", writers, GO_ROWS, "pack(row)", "pack(row, order)");
    let variadic = ["order *Order, rows ...int", ORDER];
    typed_conflicts("a.go", variadic, GO_ROWS, "pack(row)", "pack(row, len(rows))");
}

#[test]
fn go_a_type_that_the_edit_only_reaches() {
    let named = ["order *Order, rows []*Row", "order *Order, rows []Named"];
    // Through the variable of the loop.
    typed_conflicts("a.go", named, GO_ROWS, "pack(row)", "pack(row == nil)");
    typed_clean("a.go", [named[0]; 2], GO_ROWS, "pack(row)", "pack(row == nil)");
    let order = ["order *Order, rows []int", "order Named, rows []int"];
    // Through another variable.
    let code = &GO_ROWS.replace("check(row)", "o := order").replace("tag(row)", "tag(o)");
    typed_conflicts("a.go", order, code, "pack(row)", "pack(row, o == nil)");
    let code = &GO_ROWS.replace("pack(row)", "pack(o)").replace("check(row)", "o := order");
    typed_conflicts("a.go", order, code, "pack(o)", "pack(o == nil)");
    // On another line of the statement.
    let code = &GO_ROWS.replace("pack(row)", "pack(order ==\n\t\tother)");
    typed_conflicts("a.go", order, code, "other)", "nil)");
    typed_clean("a.go", [order[0]; 2], code, "other)", "nil)");
    // In the head of a switch.
    let code = &GO_ROWS.replace(
        "pack(row)",
        "switch order {\n\tcase first:\n\t\tpack(row)\n\t}",
    );
    typed_conflicts("a.go", order, code, "case first:", "case nil:");
}

#[test]
fn go_a_local_or_a_type_parameter() {
    let edit = |text: &str| swap_line(text, "pack(row)", "pack(row, order == nil)");
    let local = ["key int, rows []int", "order *Order, rows []int"];
    let [base, moved] =
        [false, true].map(|m| typed("a.go", local, "order := load(key)", GO_ROWS, m));
    conflicts("a.go", &base, &moved, &edit(&base));
    // `Order` is something else in the helper.
    let [base, moved] =
        [false, true].map(|m| typed("a.go", ["order Order, rows []int"; 2], "", GO_ROWS, m));
    let generic = swap(&moved, "func process(", "func process[Order Named](");
    conflicts("a.go", &base, &generic, &edit(&base));
    clean("a.go", &base, &moved, &edit(&base), &edit(&moved));
}

#[test]
fn go_a_result_of_another_type() {
    let file = |results: [&str; 2], moved: bool| {
        let code = |tabs: &str| {
            let lines = "for _, row := range rows {\n\tcheck(row)\n\tpack(row)\n\ttag(row)\n}\nreturn failed(rows)";
            lines.lines().map(|l| format!("{tabs}{l}\n")).collect::<String>()
        };
        let (inner, helper) = if moved {
            let head = format!("\nfunc process(rows []int) {} {{\n", results[1]);
            ("\t\treturn process(rows)\n".to_owned(), format!("{head}{}}}\n", code("\t")))
        } else {
            (code("\t\t"), String::new())
        };
        format!(
            "package a\n\nfunc ship(rows []int) {} {{\n\tif len(rows) > 0 {{\n{inner}\t}}\n\treturn done(rows)\n}}\n{helper}",
            results[0]
        )
    };


    let edit = |text: &str| swap_line(text, "return failed(rows)", "return nil");
    let base = file(["error", "error"], false);
    let moved = file(["error", "error"], true);
    clean("a.go", &base, &moved, &edit(&base), &edit(&moved));
    // A nil `*Failure` is an error that is not nil.
    let moved = file(["error", "*Failure"], true);
    conflicts("a.go", &base, &moved, &edit(&base));
}

#[test]
fn ts_a_parameter_of_another_type() {
    const ORDER: &str = "order: Order, rows: Row[]";
    let used = &TS_ROWS.replace("pack(row);", "pack(row, order);");
    let id = "pack(row, order.id);";
    typed_clean("a.ts", [ORDER; 2], TS_ROWS, "pack(row);", id);
    typed_clean("a.ts", [ORDER; 2], used, "pack(row, order);", id);
    for other in [
        "order: Pick<Order, 'title'>, rows: Row[]",
        "order: unknown, rows: Row[]",
        "order?: Order, rows: Row[]",
        "order, rows: Row[]",
    ] {
        typed_conflicts("a.ts", [ORDER, other], TS_ROWS, "pack(row);", id);
        typed_conflicts("a.ts", [ORDER, other], used, "pack(row, order);", id);
    }
    // What a condition around the call tells of it is lost in the helper.
    for both in ["order: Order | null, rows: Row[]", "order: unknown, rows: Row[]"] {
        typed_conflicts("a.ts", [both; 2], TS_ROWS, "pack(row);", id);
    }
    // Without types there is nothing to compare.
    typed_clean("a.js", ["order, rows"; 2], TS_ROWS, "pack(row);", id);
}

#[test]
fn ts_a_local_that_became_a_parameter() {
    let params = ["key: Key, rows: Row[]", "order: Order, rows: Row[]"];
    let code = TS_ROWS.replace("pack(row);", "pack(order);");
    let [base, moved] =
        [false, true].map(|m| typed("a.ts", params, "const order = load(key);", &code, m));
    // Still the same argument of the same call.
    let more = |text: &str| swap_line(text, "pack(order);", "pack(order, 1);");
    clean("a.ts", &base, &moved, &more(&base), &more(&moved));
    for to in ["pack(order.id);", "pack(row, order);", "send(order);", "pack(order, order);"] {
        conflicts("a.ts", &base, &moved, &swap_line(&base, "pack(order);", to));
    }
}

#[test]
fn python_a_parameter_of_another_type() {
    let id = "pack(row, order.id)";
    let (typed_order, plain) = ("order: Order, rows: list", "order, rows");
    typed_clean("a.py", [plain; 2], PY_ROWS, "pack(row)", id);
    typed_clean("a.py", [typed_order; 2], PY_ROWS, "pack(row)", id);
    typed_conflicts("a.py", [typed_order, "order: Named, rows: list"], PY_ROWS, "pack(row)", id);
    typed_conflicts("a.py", [plain, typed_order], PY_ROWS, "pack(row)", id);
}

#[test]
fn go_a_variable_that_comes_back_as_another_type() {
    // `retry` may return a `*Failure`, which `error` turns into one not nil.
    let code = "\tcheck(order)\n\terr := load(order)\n\tpack(order)\n\ttag(order)\n";
    let file = |body: &str| format!("package a\n\nfunc Ship(order *Order) {{\n\tbegin(order)\n{body}}}\n");
    let base = file(&format!("{code}\tpost(err)\n"));
    let moved = format!(
        "{}\nfunc process(order *Order) error {{\n{code}\treturn err\n}}\n",
        file("\terr := process(order)\n\tpost(err)\n")
    );
    let (load, retry) = ("err := load(order)", "err := retry(order)");
    follows("a.go", &base, &moved, "pack(order)", "pack(order, 1)");
    all_conflict("a.go", &base, &[moved], load, retry);
}
