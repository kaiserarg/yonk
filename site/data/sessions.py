#!/usr/bin/env python3
"""Records the terminal output that the Checks, Queue and Tools pages show.

    python3 site/data/sessions.py [--yonk BIN]     # rewrites site/data/sessions.json

Everything runs in a temporary directory, offline. `breaks` are pairs of
changes that plain git merges without a conflict and `yonk check` flags;
`tools` are commands run in a small TypeScript shop with two agents'
worktrees; `queue` is the merge queue on a local remote, a policy, and what
they print. test_site.py runs this again and compares.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent

# name, file each side touches, base files, A's edits, B's edits. An edit is
# (path, old, new); old None appends or creates.
BREAKS = [
    ("rename", {
        "src/format.ts": 'export function formatPrice(cents: number): string {\n  return "$" + (cents / 100).toFixed(2);\n}\n',
        "src/cart.ts": 'import { formatPrice } from "./format";\n\nexport const label = (cents: number) => formatPrice(cents);\n',
    }, [("src/format.ts", "formatPrice", "formatMoney"), ("src/cart.ts", "formatPrice", "formatMoney")],
       [("src/receipt.ts", None, 'import { formatPrice } from "./format";\n\nexport const line = (name: string, cents: number) =>\n  name + " " + formatPrice(cents);\n')]),
    ("arity", {
        "mail.py": "def send(to, body):\n    return deliver(to, body)\n",
        "signup.py": "from mail import send\n\n\ndef welcome(user):\n    send(user.email, \"Welcome\")\n",
    }, [("mail.py", "def send(to, body):\n    return deliver(to, body)", "def send(to, subject, body):\n    return deliver(to, subject, body)"),
        ("signup.py", 'send(user.email, "Welcome")', 'send(user.email, "Hello", "Welcome")')],
       [("billing.py", None, "from mail import send\n\n\ndef remind(user):\n    send(user.email, \"Your invoice is due\")\n")]),
    ("field", {
        "src/user.ts": "export interface User {\n  name: string;\n}\n",
        "src/seed.ts": 'import type { User } from "./user";\n\nexport const admin: User = { name: "Ada" };\n',
    }, [("src/user.ts", "  name: string;\n", "  name: string;\n  role: string;\n"), ("src/seed.ts", '{ name: "Ada" }', '{ name: "Ada", role: "admin" }')],
       [("src/guest.ts", None, 'import type { User } from "./user";\n\nexport const guest: User = { name: "Guest" };\n')]),
    ("duplicate", {
        "store/store.go": "package store\n\ntype Store struct{}\n",
    }, [("store/retry.go", None, "package store\n\nfunc backoff(n int) int {\n\treturn n * 100\n}\n")],
       [("store/http.go", None, "package store\n\nfunc backoff(n int) int {\n\treturn 1 << n\n}\n")]),
    ("dependency", {
        "package.json": '{\n  "name": "shop",\n  "dependencies": {\n    "date-fns": "^4.1.0",\n    "zod": "^3.24.0"\n  }\n}\n',
        "src/day.ts": 'import { format } from "date-fns";\n\nexport const day = (d: Date) => format(d, "yyyy-MM-dd");\n',
    }, [("package.json", '    "date-fns": "^4.1.0",\n', ""),
        ("src/day.ts", None, None), ("src/day.ts", 0, "export const day = (d: Date) => d.toISOString().slice(0, 10);\n")],
       [("src/month.ts", None, 'import { format } from "date-fns";\n\nexport const month = (d: Date) => format(d, "yyyy-MM");\n')]),
    ("both", {
        "price.py": "def price(item, user):\n    total = item.cents\n    if user.member:\n        total = total * 90 // 100\n    if item.fragile:\n        total = total + 500\n    return total\n",
    }, [("price.py", "    total = item.cents\n", "    total = item.cents * item.quantity\n")],
       [("price.py", "        total = total + 500\n", "        total = total + 500 * item.quantity\n")]),
]

SHOP = {
    "src/format.ts": 'export function formatPrice(cents: number): string {\n  return "$" + (cents / 100).toFixed(2);\n}\n\nexport function formatDate(day: Date): string {\n  return day.toISOString().slice(0, 10);\n}\n',
    "src/cart.ts": 'import { formatPrice } from "./format";\n\nexport interface Item { name: string; cents: number; quantity: number }\n\nexport function total(items: Item[]): number {\n  return items.reduce((sum, item) => sum + item.cents, 0);\n}\n\nexport function summary(items: Item[]): string {\n  return items.length + " items, " + formatPrice(total(items));\n}\n',
    "src/users.ts": 'export function fullName(first: string, last: string): string {\n  return first + " " + last;\n}\n',
    "package.json": '{ "name": "shop", "devDependencies": { "vitest": "^3.0.0" } }\n',
    **{f"tests/{m}.test.ts": f'import {{ expect, test }} from "vitest";\nimport {{ {f} }} from "../src/{m}";\n\ntest("{f}", () => {{\n  expect({f}).toBeDefined();\n}});\n'
       for m, f in (("format", "formatPrice"), ("cart", "total"), ("users", "fullName"))},
}
SLUG = ("export function slugify(title: string): string {\n  const words = title.toLowerCase().trim().split(/[^a-z0-9]+/);\n"
        '  const kept = words.filter((word) => word.length > 0);\n  return kept.join("-").slice(0, 60);\n}\n')

TASKS = """- Count quantity in the cart total
  symbols: src/cart.ts::total
- Round the cart total to whole cents
  symbols: src/cart.ts::total
- Trim spaces in names
  symbols: src/users.ts::fullName
"""

# Pull requests 11 and 12 pass their tests alone and fail together.
LEDGER = {
    "cart.py": "def total(items):\n    return sum(items)\n\n\ndef count(items):\n    return len(items)\n",
    "test.py": "import cart\n\nassert cart.count([5, 7]) == 2\n",
    "payments/charge.py": "def charge(card, cents):\n    return card.pay(cents)\n",
    ".yonk/policy.json": """{ "rules": [
  { "name": "no-agent-payments", "effect": "deny",
    "actors": ["agent"], "paths": ["payments/"],
    "message": "a person changes payments/" }
] }
""",
}
PULLS = [
    (11, "total: return dollars, not cents", [("cart.py", "return sum(items)", "return sum(items) / 100")]),
    (12, "receipt: print the total", [
        ("receipt.py", None, 'import cart\n\n\ndef receipt(items):\n    return f"{cart.total(items)} cents"\n'),
        ("test.py", None, 'import sys\n\nimport cart\nimport receipt\n\nassert cart.count([5, 7]) == 2\ngot = receipt.receipt([500, 700])\nif got != "1200 cents":\n    sys.exit(f"receipt: expected 1200 cents, got {got}")\n')]),
    (13, "count: skip empty lines", [("cart.py", "return len(items)", "return len([i for i in items if i])")]),
]


class Recorder:
    def __init__(self, yonk: Path, tmp: Path):
        self.tmp = tmp
        (tmp / "bin").mkdir()
        (tmp / "home").mkdir()
        (tmp / "bin" / "yonk").symlink_to(yonk)
        keep = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "YONK_", "CLAUDE", "CODEX", "CURSOR"))}
        self.env = {**keep, "PATH": f"{tmp / 'bin'}{os.pathsep}{os.environ['PATH']}", "HOME": str(tmp / "home"),
                    "YONK_AGENT": "0", "NO_COLOR": "1", "GIT_CONFIG_NOSYSTEM": "1",
                    **{f"GIT_{who}_{k}": v for who in ("AUTHOR", "COMMITTER")
                       for k, v in (("NAME", "dev"), ("EMAIL", "dev@example.com"))}}

    def sh(self, cwd: Path, *cmd: str, agent: str = "", ok: tuple[int, ...] = (0,), stdin: str | None = None):
        env = {**self.env, **({"YONK_AGENT_ID": agent} if agent else {})}
        r = subprocess.run(cmd, cwd=cwd, env=env, input=stdin, capture_output=True, text=True)
        if r.returncode not in ok:
            sys.exit(f"{' '.join(cmd)}: exit {r.returncode}\n{r.stdout}{r.stderr}")
        return r

    def repo(self, name: str, files: dict[str, str]) -> Path:
        repo = self.tmp / name
        repo.mkdir()
        self.sh(repo, "git", "init", "-q", "-b", "main")
        for path, text in files.items():
            (repo / path).parent.mkdir(parents=True, exist_ok=True)
            (repo / path).write_text(text)
        # A fixed date, so that `yonk verify` prints the same base commit each time.
        date = "2026-01-01T00:00:00Z"
        self.sh(repo, "git", "add", "-A")
        self.sh(repo, "env", f"GIT_AUTHOR_DATE={date}", f"GIT_COMMITTER_DATE={date}", "git", "commit", "-qm", "base")
        return repo

    def commit(self, repo: Path, msg: str) -> None:
        self.sh(repo, "git", "add", "-A")
        self.sh(repo, "git", "commit", "-qm", msg)

    def edit(self, repo: Path, edits) -> None:
        for path, old, new in edits:
            f = repo / path
            if new is None:
                continue
            if old is None or old == 0:
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_text(new)
            else:
                text = f.read_text()
                assert old in text, (path, old)
                f.write_text(text.replace(old, new))

    def diff(self, repo: Path, rev: str, path: str) -> list[str]:
        """The hunks between the commit both sides started from and `rev`, without headers."""
        base = self.sh(repo, "git", "merge-base", "main^1", "main^2").stdout.strip()
        text = self.sh(repo, "git", "diff", "-U1", base, rev, "--", path).stdout
        body = text[text.index("\n@@") + 1:].splitlines()
        return [line for line in body if not line.startswith(("@@", "\\"))]

    def breaks(self) -> dict:
        out = {}
        for name, files, ours, theirs in BREAKS:
            repo = self.repo(f"break-{name}", files)
            self.sh(repo, "git", "branch", "agent-b")
            self.edit(repo, ours)
            self.commit(repo, "agent A")
            self.sh(repo, "git", "checkout", "-q", "agent-b")
            self.edit(repo, theirs)
            self.commit(repo, "agent B")
            self.sh(repo, "git", "checkout", "-q", "main")
            # Plain git, no yonk driver: exit 0 means it saw no conflict.
            self.sh(repo, "git", "merge", "-q", "--no-edit", "agent-b")
            r = self.sh(repo, "yonk", "check", ok=(0, 2))
            # The first edit of each side, as git diffs it.
            side = {k: {"path": e[0][0], "diff": self.diff(repo, rev, e[0][0])}
                    for k, rev, e in (("a", "main^1", ours), ("b", "main^2", theirs))}
            out[name] = {**side, "exit": r.returncode, "out": r.stdout.rstrip("\n")}
        return out

    def runner(self, out: dict):
        def run(name, cwd, line, agent, stdin=None, ok=(0, 2, 4), stderr=True):
            r = self.sh(cwd, "sh", "-c", line, agent=agent, ok=ok, stdin=stdin)
            text = (r.stdout + (r.stderr if stderr else "")).replace(str(self.tmp), "..").rstrip("\n")
            out.setdefault(name, []).append({"at": cwd.name, "cmd": line, "exit": r.returncode, "out": text})
        return run

    def queue(self) -> dict:
        # The queue prints commits, so every date is fixed.
        self.env.update(dict.fromkeys(("GIT_AUTHOR_DATE", "GIT_COMMITTER_DATE"), "2026-01-01T00:00:00Z"),
                        PYTHONDONTWRITEBYTECODE="1")
        remote = self.tmp / "origin.git"
        self.sh(self.tmp, "git", "init", "-q", "--bare", "-b", "main", str(remote))
        app = self.repo("app", LEDGER)
        self.sh(app, "git", "remote", "add", "origin", str(remote))
        self.sh(app, "git", "push", "-q", "origin", "main")
        out = {}
        run = self.runner(out)
        for number, title, edits in PULLS:
            self.sh(app, "git", "checkout", "-q", "-B", f"pr-{number}", "main")
            self.edit(app, edits)
            self.commit(app, title)
            # Each one passes on its own.
            self.sh(app, "python3", "test.py")
            self.sh(app, "git", "push", "-q", "origin", f"HEAD:refs/pull/{number}/head")
            self.sh(app, "yonk", "queue", "enqueue", "--remote", "origin", "--pr", str(number), "--head", "HEAD")
        run("run", app, "yonk queue status --remote origin", "")
        # The queue passes the output of the tests on to stderr.
        run("run", app, 'yonk queue run --remote origin --test-cmd "python3 test.py"', "", stderr=False)
        run("wait", app, "yonk queue status --remote origin --pr 12", "")
        self.sh(app, "git", "checkout", "-q", "-B", "agent-c", "main")
        self.edit(app, [("payments/charge.py", "card.pay(cents)", "card.pay(cents, retry=True)")])
        self.commit(app, "retry a charge")
        run("policy", app, "cat .yonk/policy.json", "")
        run("policy", app, "yonk policy check --base main", "", ok=(1,))
        return out

    def tools(self) -> dict:
        shop = self.repo("shop", SHOP)
        a, b = self.tmp / "agent-a", self.tmp / "agent-b"
        self.sh(shop, "git", "worktree", "add", "-q", "-b", "agent-a", str(a))
        self.sh(shop, "git", "worktree", "add", "-q", "-b", "agent-b", str(b))
        out = {}
        run = self.runner(out)
        (a / "tasks.md").write_text(TASKS)
        run("plan", a, "yonk plan --tasks tasks.md", "agent-a")
        (a / "tasks.md").unlink()
        run("claim", a, "yonk claim src/cart.ts::total", "agent-a")
        run("claim", b, "yonk claim src/cart.ts::total", "agent-b")
        run("read", b, "yonk outline src/cart.ts", "agent-b")
        run("read", b, "yonk context src/format.ts::formatPrice", "agent-b")
        self.edit(a, [("src/cart.ts", "sum + item.cents", "sum + item.cents * item.quantity")])
        self.commit(a, "count quantity")
        run("radar", b, "yonk radar src/cart.ts::total", "agent-b")
        new = 'export function fullName(first: string, last: string): string {\n  return [first, last].filter(Boolean).join(" ");\n}\n'
        run("edit", b, "yonk edit replace src/users.ts::fullName", "agent-b", stdin=new)
        run("edit", b, "yonk diff", "agent-b")
        self.commit(b, "names without gaps")
        run("verify", b, "yonk verify --list --base main", "agent-b")
        self.edit(a, [("src/slug.ts", None, SLUG)])
        self.commit(a, "slugs")
        self.edit(b, [("src/urls.ts", None, SLUG.replace("slugify", "toSlug").replace("title", "name"))])
        self.commit(b, "urls")
        run("dupes", b, "yonk dupes", "agent-b")
        run("refactor", b, "yonk refactor rename src/format.ts::formatPrice formatMoney", "agent-b")
        return out


def record(yonk: Path) -> dict:
    tmp = Path(tempfile.mkdtemp(prefix="yonk-sessions-")).resolve()
    try:
        rec = Recorder(yonk.resolve(), tmp)
        return {"breaks": rec.breaks(), "tools": rec.tools(), "queue": rec.queue()}
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--yonk", type=Path, default=HERE.parents[1] / "target" / "debug" / "yonk")
    data = record(ap.parse_args().yonk)
    (HERE / "sessions.json").write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
