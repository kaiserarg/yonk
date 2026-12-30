#!/usr/bin/env node
// Token-savings benchmark for yonk. Method and results: docs/bench/TOKENS.md.
//
//   node bench/tokens/tokens.mjs --yonk PATH --repo DIR [--repo DIR ...]
//        [--merges N] [--sample N] [--context-sample N] [--refactor-sample N]
//        [--out FILE] [--items FILE]
//
// --out gets the summary (bench/tokens/results.json); --items, every
// measured merge file, function and rename.
//
// Each --repo is a full-history clone, checked out at the commit to measure
// (bench/tokens/run.sh clones the five public benchmark repos at the commits
// pinned in bench/latest.json). Everything runs offline: git and yonk on the
// local clones, and two tokenizers that ship inside their npm packages:
// o200k_base (js-tiktoken, the GPT-4o/GPT-5 family encoding) and Anthropic's
// published tokenizer (@anthropic-ai/tokenizer, which matches older Claude
// models; current Claude models do not publish theirs). Ratios between the
// two agree closely; absolute counts are what an agent would pay with
// these tokenizers, not an invoice.
//
// Nothing is written to the repos except by `yonk refactor`, which is run
// for real and undone with `git checkout -- .` right after.

import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Tiktoken } from "js-tiktoken/lite";
import o200k from "js-tiktoken/ranks/o200k_base";
import anthropic from "@anthropic-ai/tokenizer";

// ---------- arguments ----------

const args = {
  yonk: "yonk",
  repos: [],
  merges: 300,
  sample: 150,
  contextSample: 40,
  refactorSample: 40,
  out: null,
  items: null,
};
{
  const a = process.argv.slice(2);
  for (let i = 0; i < a.length; i++) {
    const v = a[i + 1];
    switch (a[i]) {
      case "--yonk": args.yonk = path.resolve(v); i++; break;
      case "--repo": args.repos.push(path.resolve(v)); i++; break;
      case "--merges": args.merges = +v; i++; break;
      case "--sample": args.sample = +v; i++; break;
      case "--context-sample": args.contextSample = +v; i++; break;
      case "--refactor-sample": args.refactorSample = +v; i++; break;
      case "--out": args.out = path.resolve(v); i++; break;
      case "--items": args.items = path.resolve(v); i++; break;
      case "-h": case "--help":
        console.log(fs.readFileSync(new URL(import.meta.url), "utf8").split("\n").slice(1).filter((l, i, a) => a.slice(0, i + 1).every((x) => x.startsWith("//"))).map((l) => l.replace(/^\/\/ ?/, "")).join("\n"));
        process.exit(0);
      default:
        console.error(`tokens.mjs: unknown argument ${a[i]}`);
        process.exit(2);
    }
  }
  if (args.repos.length === 0) {
    console.error("tokens.mjs: give at least one --repo DIR");
    process.exit(2);
  }
}

// ---------- tokenizers ----------

const enc = new Tiktoken(o200k);
// countTokens() builds a fresh tokenizer per call; keep one instead.
const claude = anthropic.getTokenizer();
// [o200k_base, anthropic]
function tok(s) {
  if (!s) return [0, 0];
  return [enc.encode(s, "all").length, claude.encode(s.normalize("NFKC"), "all").length];
}
const add = (a, b) => [a[0] + b[0], a[1] + b[1]];
const ZERO = [0, 0];
const sum = (xs) => xs.reduce(add, ZERO);

// A tool call as the model writes it: the JSON arguments object.
const toolCall = (obj) => JSON.stringify(obj);
// A shell command run through a Bash tool.
const bash = (command) => toolCall({ command });
// What a file-read tool returns: `cat -n` style, line number and tab.
function catN(lines, first = 1) {
  return lines.map((l, i) => `${String(first + i).padStart(6)}\t${l}`).join("\n");
}
// Claude Code's Read returns at most 2,000 lines unless the agent pages.
const READ_LIMIT = 2000;

// ---------- process helpers ----------

const ENV = { ...process.env, YONK_AGENT: "1", YONK_STATS: "0", GIT_TERMINAL_PROMPT: "0" };

function run(cmd, argv, opts = {}) {
  const r = spawnSync(cmd, argv, {
    encoding: "utf8",
    maxBuffer: 1 << 28,
    env: ENV,
    ...opts,
  });
  return { code: r.status, out: r.stdout ?? "", err: r.stderr ?? "" };
}
const git = (repo, ...a) => execFileSync("git", ["-C", repo, ...a], { encoding: "utf8", maxBuffer: 1 << 28 });
const gitBuf = (repo, ...a) => execFileSync("git", ["-C", repo, ...a], { maxBuffer: 1 << 28 });
const yonk = (cwd, ...a) => {
  const opts = typeof a.at(-1) === "object" ? a.pop() : {};
  return run(args.yonk, a, { cwd, ...opts });
};

// ---------- stats ----------

function median(xs) {
  if (xs.length === 0) return null;
  const s = [...xs].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}
const round = (x, d = 3) => (x == null || !isFinite(x) ? null : Math.round(x * 10 ** d) / 10 ** d);
// Totals and medians of named token columns over items: { col: [o200k, anthropic] }.
function summarize(items, cols) {
  const out = { n: items.length, totals: {}, medians: {} };
  for (const c of cols) {
    out.totals[c] = sum(items.map((i) => i[c]));
    out.medians[c] = [0, 1].map((k) => median(items.map((i) => i[c][k])));
  }
  return out;
}
// Ratio of two totals, per tokenizer.
const ratio = (a, b) => [round(a[0] / b[0]), round(a[1] / b[1])];

// Evenly spaced deterministic sample.
function sample(xs, n) {
  if (xs.length <= n) return xs;
  const step = xs.length / n;
  return Array.from({ length: n }, (_, i) => xs[Math.floor(i * step)]);
}

function log(...a) {
  console.error(...a);
}

// ---------- corpus ----------

const CODE_EXT = new Set([".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go"]);
const SKIP = /(^|\/)(node_modules|vendor|third_party|fixtures|testdata|dist|build)\/|\.min\.js$|\.d\.ts$/;

function codeFiles(repo) {
  return git(repo, "ls-files")
    .split("\n")
    .filter((f) => f && CODE_EXT.has(path.extname(f)) && !SKIP.test(f));
}

// Functions and methods of two lines or more, from `yonk outline --json`.
function functions(repo, files) {
  const fns = [];
  for (let i = 0; i < files.length; i += 200) {
    const r = yonk(repo, "outline", "--json", ...files.slice(i, i + 200));
    if (r.code !== 0 && !r.out) continue;
    let doc;
    try {
      doc = JSON.parse(r.out);
    } catch {
      continue;
    }
    for (const f of doc.files ?? []) {
      const walk = (es) => {
        for (const e of es ?? []) {
          if ((e.kind === "fn" || e.kind === "method") && e.end > e.start) {
            fns.push({ path: f.path, name: e.name, kind: e.kind, start: e.start, end: e.end, top: e.kind === "fn" });
          }
          walk(e.members);
        }
      };
      walk(f.entities);
    }
  }
  return fns;
}

const fileCache = new Map();
function readLines(repo, p) {
  const k = `${repo}\0${p}`;
  if (!fileCache.has(k)) fileCache.set(k, fs.readFileSync(path.join(repo, p), "utf8").split("\n"));
  return fileCache.get(k);
}

function countOccurrences(hay, needle) {
  if (!needle) return 0;
  let n = 0;
  for (let i = hay.indexOf(needle); i !== -1; i = hay.indexOf(needle, i + 1)) n++;
  return n;
}

// The fewest lines around line index `at` (0-based) of `lines`, growing
// downwards then upwards, that occur exactly once in the file.
function uniqueWindow(lines, text, lo, hi) {
  for (let grow = 0; grow < 40; grow++) {
    const a = Math.max(0, lo - (grow >> 1));
    const b = Math.min(lines.length - 1, hi + ((grow + 1) >> 1));
    const s = lines.slice(a, b + 1).join("\n");
    if (countOccurrences(text, s) === 1) return { a, b, s };
  }
  return null;
}

// ---------- (A) merge conflicts ----------

const CHANGELOG = /(^|\/)(changelog|history|changes|news)(\.[a-z]+)?$/i;
const LOCKFILE = /(^|\/)(package-lock\.json|yarn\.lock|pnpm-lock\.yaml|Cargo\.lock|go\.sum|uv\.lock|poetry\.lock)$/;
function fileKind(p) {
  if (LOCKFILE.test(p)) return "lockfile";
  if (CHANGELOG.test(p)) return "changelog";
  if (CODE_EXT.has(path.extname(p))) return "code";
  if (/\.(json|ya?ml|toml|ini|cfg)$/.test(p) || /(^|\/)\.github\//.test(p)) return "config";
  if (/\.(md|rst|txt)$/.test(p)) return "docs";
  return "other";
}

// Conflict blocks of a file merged with `merge` style markers.
function conflictBlocks(text) {
  const lines = text.split("\n");
  const blocks = [];
  for (let i = 0; i < lines.length; i++) {
    if (!lines[i].startsWith("<<<<<<<")) continue;
    let mid = -1, end = -1, base = -1;
    for (let j = i + 1; j < lines.length; j++) {
      if (lines[j].startsWith("|||||||") && base < 0 && mid < 0) base = j;
      else if (lines[j].startsWith("=======") && mid < 0) mid = j;
      else if (lines[j].startsWith(">>>>>>>") && mid >= 0) { end = j; break; }
    }
    if (end < 0) break;
    blocks.push({ start: i, end, ours: lines.slice(i + 1, base >= 0 ? base : mid), theirs: lines.slice(mid + 1, end) });
    i = end;
  }
  return { lines, blocks };
}

// What an agent pays to resolve one conflicted file by hand:
//  - read: the conflict hunks with 3 lines of context (lower bound: a
//    targeted `git diff`), or the whole conflicted file (a plain Read);
//  - write: one search-and-replace per hunk, old_string = the hunk with its
//    markers, new_string = both sides kept (the resolution for the adjacent
//    additions yonk merges cleanly).
function resolutionCost(p, merged) {
  const { lines, blocks } = conflictBlocks(merged);
  const hunks = blocks.map((b) => lines.slice(Math.max(0, b.start - 3), Math.min(lines.length, b.end + 4)).join("\n"));
  const readHunks = tok(hunks.join("\n...\n"));
  const readFile = tok(catN(lines.slice(0, READ_LIMIT)));
  const write = sum(
    blocks.map((b) =>
      tok(toolCall({ file_path: p, old_string: lines.slice(b.start, b.end + 1).join("\n"), new_string: [...b.ours, ...b.theirs].join("\n") })),
    ),
  );
  return { hunks: blocks.length, conflict_lines: sum(blocks.map((b) => [b.end - b.start + 1, 0]))[0], read_hunks: readHunks, read_file: readFile, write };
}

function benchConflicts(repo, tmp) {
  const merges = git(repo, "rev-list", "--merges", "--max-parents=2", `--max-count=${args.merges}`, "HEAD").split("\n").filter(Boolean);
  const files = [];
  const noMarkers = [];
  let skipped = 0;
  let conflictedMerges = 0;
  for (const m of merges) {
    const r = run("git", ["-C", repo, "merge-tree", "--write-tree", `${m}^1`, `${m}^2`]);
    if (r.code === 0) continue;
    if (r.code !== 1) { skipped++; continue; }
    conflictedMerges++;
    const stages = new Map();
    for (const line of r.out.split("\n").slice(1)) {
      if (!line) break;
      const mt = line.match(/^(\d+) ([0-9a-f]+) ([123])\t(.*)$/);
      if (!mt) continue;
      if (mt[1] !== "100644" && mt[1] !== "100755") continue; // submodule or link
      if (!stages.has(mt[4])) stages.set(mt[4], {});
      stages.get(mt[4])[mt[3]] = mt[2];
    }
    for (const [p, st] of stages) {
      if (!st[2] || !st[3]) { skipped++; continue; } // modify/delete: not a text merge
      const blob = (oid) => (oid ? gitBuf(repo, "cat-file", "blob", oid) : Buffer.alloc(0));
      const [b, o, t] = [blob(st[1]), blob(st[2]), blob(st[3])];
      if ([b, o, t].some((x) => x.includes(0))) { skipped++; continue; } // binary
      const dir = fs.mkdtempSync(path.join(tmp, "m-"));
      const fb = path.join(dir, "base"), fo = path.join(dir, "ours"), ft = path.join(dir, "theirs");
      fs.writeFileSync(fb, b); fs.writeFileSync(fo, o); fs.writeFileSync(ft, t);
      const g = run("git", ["merge-file", "-p", "-L", "ours", "-L", "base", "-L", "theirs", fo, fb, ft], { cwd: dir });
      if (g.code === 0) {
        // git's merge left the file conflicted only because of an attribute
        // (`-merge` on a lockfile, say): no markers for an agent to read.
        noMarkers.push({ merge: m.slice(0, 12), path: p, kind: fileKind(p) });
        fs.rmSync(dir, { recursive: true });
        continue;
      }
      const out = path.join(dir, "yonk-out");
      const y = run(args.yonk, ["merge", "--conflict-style", "merge", "-o", out, fb, fo, ft, p], { cwd: dir });
      const yText = fs.existsSync(out) ? fs.readFileSync(out, "utf8") : null;
      const git_ = resolutionCost(p, g.out);
      const entry = { merge: m.slice(0, 12), path: p, kind: fileKind(p), git: git_ };
      if (y.code === 0 && yText != null) {
        entry.yonk = "clean";
      } else if (y.code === 1 && yText != null) {
        entry.yonk = "conflict";
        entry.yonk_cost = resolutionCost(p, yText);
      } else {
        entry.yonk = "error";
      }
      files.push(entry);
      fs.rmSync(dir, { recursive: true });
    }
  }
  return { merges: merges.length, conflicted_merges: conflictedMerges, skipped, files, noMarkers };
}

// ---------- (B) edits, (C) reads ----------

function editTool(p, oldS, newS) {
  return tok(toolCall({ file_path: p, old_string: oldS, new_string: newS }));
}

// Single-quote a string for the shell.
const shq = (s) => `'${s.replace(/'/g, "'\\''")}'`;
// The target is quoted only when the shell needs it.
const shArg = (s) => (/^[\w./:@%+-]+$/.test(s) ? s : shq(s));
const patchCall = (target, oldS, newS) => bash(`yonk edit patch ${shArg(target)} --old ${shq(oldS)} --new ${shq(newS)}`);

// Whether `got` is the file `want`, the added line `at` (0-based) allowed
// any indentation: after a blank line the bench's marker copies that
// line's empty indent, where yonk puts it at the indentation of its block.
function sameEdit(got, want, at) {
  if (got === want) return true;
  const g = got.split("\n");
  const w = want.split("\n");
  return g.length === w.length && g.every((l, i) => l === w[i] || (i === at && l.trim() === w[i].trim()));
}

// Whether `yonk edit patch` turns the file into `want` (see sameEdit).
function patchLands(repo, target, oldS, newS, want, at) {
  const r = yonk(repo, "--dry-run", "edit", "patch", target, "--old", oldS, "--new", newS, "--json");
  if (r.code !== 0) return false;
  try {
    return sameEdit(JSON.parse(r.out).text, want, at);
  } catch {
    return false;
  }
}

// The fewest lines around the change (old lines lo..hi, 0-based, the new
// line inserted before hi) that yonk accepts as unique inside the entity,
// shared indent stripped. Grows downwards then upwards, like uniqueWindow,
// but never past the function's first or last line.
function patchWindow(repo, target, lines, first, lastLine, lo, hi, added, want) {
  for (let grow = 0; grow < 40; grow++) {
    const a = Math.max(first, lo - (grow >> 1));
    const b = Math.min(lastLine, hi + ((grow + 1) >> 1));
    const oldL = lines.slice(a, b + 1);
    const newL = [...lines.slice(a, hi), added, ...lines.slice(hi, b + 1)];
    const ind = Math.min(...oldL.filter((l) => l.trim()).map((l) => l.match(/^\s*/)[0].length));
    const strip = (l) => l.slice(Math.min(ind, l.match(/^\s*/)[0].length));
    const oldS = oldL.map(strip).join("\n");
    const newS = newL.map(strip).join("\n");
    const r = yonk(repo, "--dry-run", "edit", "patch", target, "--old", oldS, "--new", newS, "--json");
    if (r.code === 0) {
      let doc;
      try { doc = JSON.parse(r.out); } catch { return null; }
      // A clean answer that is not the intended file would be a wrong edit.
      return sameEdit(doc.text, want, hi) ? { old: oldS, new: newS } : { old: oldS, new: newS, wrong: true };
    }
    if (!/places/.test(r.err)) return null;
  }
  return null;
}

// Columns of a line's indentation, a tab counting 4.
function indentCols(l) {
  let c = 0;
  for (const ch of l.match(/^\s*/)[0]) c = ch === "\t" ? c - (c % 4) + 4 : c + 1;
  return c;
}

// `l` with `n` columns of indentation removed. What is left is re-written
// as spaces when the cut falls inside a tab, or off a tab stop with a tab
// still to come (its width would change); lines with less are left bare.
function stripCols(l, n) {
  const ws = l.match(/^\s*/)[0];
  const cols = indentCols(l);
  if (cols <= n) return l.slice(ws.length);
  let c = 0;
  let i = 0;
  while (i < ws.length && c < n) c = ws[i++] === "\t" ? c - (c % 4) + 4 : c + 1;
  const keep = c === n && (n % 4 === 0 || !ws.slice(i).includes("\t"));
  return keep ? l.slice(i) : " ".repeat(cols - n) + l.slice(ws.length);
}

function benchReadsAndEdits(repo, fns) {
  const reads = [];
  const edits = [];
  for (const f of fns) {
    const lines = readLines(repo, f.path);
    const text = lines.join("\n");
    const body = lines.slice(f.start - 1, f.end);
    const target = `${f.path}::${f.name}`;

    // (C) reads
    const show = yonk(repo, "show", target);
    if (show.code !== 0) continue;
    const showCmd = bash(`yonk show '${target}'`);
    reads.push({
      target,
      file_lines: lines.length,
      fn_lines: f.end - f.start + 1,
      read_file: tok(catN(lines.slice(0, READ_LIMIT))),
      read_range: tok(catN(body, f.start)),
      yonk_show: add(tok(show.out), tok(showCmd)),
    });

    // (B) edits: the same change both ways. The change is one new line
    // before the function's last line (a marker comment), as `yonk bench
    // edit` does.
    const last = f.end - 1; // 0-based index of the last line
    const indent = (lines[last - 1] ?? "").match(/^\s*/)[0];
    const comment = f.path.endsWith(".py") ? "# edited" : "// edited";
    const newLines = [...lines.slice(f.start - 1, last), indent + comment, lines[last]];
    const fnText = body.join("\n");
    const newFnText = newLines.join("\n");
    // whole-function rewrite
    const srWhole = editTool(f.path, fnText, newFnText);
    const wholeUnique = countOccurrences(text, fnText) === 1;
    // smallest unique snippet around the change
    const win = uniqueWindow(lines, text, last - 1, last);
    const srSmall = win
      ? editTool(f.path, win.s, [...lines.slice(win.a, last), indent + comment, ...lines.slice(last, win.b + 1)].join("\n"))
      : null;
    const yonkEdit = tok(bash(`yonk edit replace '${target}' <<'EOF'\n${newFnText}\nEOF`));
    const newFile = [...lines.slice(0, last), indent + comment, ...lines.slice(last)].join("\n");
    // yonk edit patch: the fewest lines around the change that are unique
    // inside the function (yonk decides, by refusing an ambiguous one),
    // sent with their shared indent stripped, which yonk tolerates.
    // An agent names the entity as briefly as yonk accepts: the member's
    // own name when that finds the same entity.
    const short = `${f.path}::${f.name.split(".").pop()}`;
    const patchTarget = short !== target && yonk(repo, "show", short).out === show.out ? short : target;
    const pw = patchWindow(repo, patchTarget, lines, f.start - 1, f.end - 1, last - 1, last, indent + comment, newFile);
    const yonkPatch = pw ? tok(patchCall(patchTarget, pw.old, pw.new)) : null;
    // Drift: the agent's copy of the old text has tabs as 4 spaces, or the
    // shared indent stripped. Does that copy still match exactly once?
    const tabs = fnText.replace(/^\t+/gm, (m) => "    ".repeat(m.length));
    // Shared indent stripped by columns (a tab is 4), as an agent copying
    // the rendered text would: a tab-led line under 2-space indent ("\t * doc"
    // in a JSDoc) keeps 3 columns, not loses its tab and space.
    const minIndent = Math.min(...body.filter((l) => l.trim()).map(indentCols));
    const dedent = body.map((l) => stripCols(l, minIndent)).join("\n");
    // The same drifted copies as `yonk edit patch --old`, the new text
    // drifted the same way: does yonk still land the exact change?
    const drift = (t) => t.replace(/^\t+/gm, (m) => "    ".repeat(m.length));
    const dedentNew = newLines.map((l) => stripCols(l, minIndent)).join("\n");
    edits.push({
      target,
      whole_unique: wholeUnique,
      tabs_drift_fails: tabs !== fnText && countOccurrences(text, tabs) !== 1,
      dedent_drift_fails: dedent !== fnText && countOccurrences(text, dedent) !== 1,
      patch_found: pw != null,
      patch_wrong: pw?.wrong === true,
      patch_tabs_drift_fails: tabs !== fnText && !patchLands(repo, target, tabs, drift(newFnText), newFile, last),
      patch_dedent_drift_fails: dedent !== fnText && !patchLands(repo, target, dedent, dedentNew, newFile, last),
      sr_whole: srWhole,
      sr_small: srSmall ?? srWhole,
      yonk_edit: yonkEdit,
      // No window yonk accepts: the agent falls back to `yonk edit replace`.
      yonk_patch: yonkPatch ?? yonkEdit,
      // A failed search-and-replace costs the error, a fresh read of the
      // function and the call again.
      retry: add(tok(catN(body, f.start)), srWhole),
    });
  }
  return { reads, edits };
}

function benchContext(repo, fns) {
  const out = [];
  for (const f of fns) {
    const target = `${f.path}::${f.name}`;
    const short = f.name.split(".").pop().replace(/^(get|set) /, "");
    if (!/^[A-Za-z_$][\w$]*$/.test(short)) continue;
    const c = yonk(repo, "context", target);
    if (c.code !== 0) continue;
    const lines = readLines(repo, f.path);
    // Without yonk: read the function, then `git grep -nw name` for callers.
    const grep = run("git", ["-C", repo, "grep", "-nw", "--", short]);
    out.push({
      target,
      baseline: add(add(tok(catN(lines.slice(f.start - 1, f.end), f.start)), tok(grep.out)), tok(bash(`git grep -nw ${short}`))),
      yonk_context: add(tok(c.out), tok(bash(`yonk context '${target}'`))),
    });
  }
  return out;
}

// ---------- (D) refactor ----------

function benchRefactor(repo, fns) {
  const out = [];
  for (const f of fns) {
    if (!f.top || !/^[A-Za-z_]\w{3,}$/.test(f.name)) continue;
    // Cheap pre-filter: the name must appear as a word at least 3 times.
    const hits = run("git", ["-C", repo, "grep", "-cw", "--", f.name]).out.split("\n").reduce((n, l) => n + (+l.split(":").pop() || 0), 0);
    if (hits < 3) continue;
    const target = `${f.path}::${f.name}`;
    const to = `${f.name}Renamed`;
    const dry = yonk(repo, "refactor", "rename", target, to, "--dry-run", "--json");
    let doc;
    try { doc = JSON.parse(dry.out); } catch { continue; }
    if (!doc.ok) continue;
    const sites = doc.files.reduce((n, x) => n + x.edits, 0);
    if (sites < 3) continue; // definition plus at least two callers
    // Yonk: one call, run for real for its output. Its `git diff -U0` gives
    // the changed lines for the baseline, then the change is undone.
    const real = yonk(repo, "refactor", "rename", target, to);
    const diff = run("git", ["-C", repo, "diff", "-U0", "--no-color", "--no-ext-diff"]).out;
    git(repo, "checkout", "--", ".");
    if (real.code !== 0) continue;
    const changed = new Map(); // path -> old line numbers (1-based)
    let cur = null;
    for (const dl of diff.split("\n")) {
      if (dl.startsWith("--- a/")) { cur = dl.slice(6); changed.set(cur, []); continue; }
      const h = dl.match(/^@@ -(\d+)(?:,(\d+))? /);
      if (h && cur) {
        const n = h[2] === undefined ? 1 : +h[2];
        for (let i = 0; i < n; i++) changed.get(cur).push(+h[1] + i);
      }
    }
    // Baseline: find the uses, then one search-and-replace per changed line.
    const word = new RegExp(`\\b${f.name}\\b`, "g");
    const grep = run("git", ["-C", repo, "grep", "-nw", "--", f.name]);
    let srEdits = ZERO;
    let reads = ZERO;
    let calls = 0;
    let replaceAll = ZERO;
    for (const [file, lns] of changed) {
      const lines = readLines(repo, file);
      const text = lines.join("\n");
      reads = add(reads, tok(catN(lines.slice(0, READ_LIMIT))));
      // Or one `replace_all` call per file: cheap, but it also rewrites
      // every other match of the word (comments, strings, other symbols).
      replaceAll = add(replaceAll, tok(toolCall({ file_path: file, old_string: f.name, new_string: to, replace_all: true })));
      for (const ln of lns) {
        const w = uniqueWindow(lines, text, ln - 1, ln - 1);
        const oldS = w ? w.s : lines[ln - 1];
        srEdits = add(srEdits, editTool(file, oldS, oldS.replace(word, to)));
        calls++;
      }
    }
    out.push({
      target,
      files: changed.size,
      sites,
      grep_word_matches: grep.out.split("\n").filter(Boolean).length,
      find_uses: add(tok(grep.out), tok(bash(`git grep -nw ${f.name}`))),
      sr_edits: srEdits,
      sr_calls: calls,
      sr_replace_all: replaceAll,
      read_touched_files: reads,
      yonk_refactor: add(tok(bash(`yonk refactor rename '${target}' ${to}`)), tok(real.out + real.err)),
      dry_run_diff_lines: doc.files.reduce((n, x) => n + x.diff.split("\n").length, 0),
      git_diff_lines: diff.split("\n").length,
    });
  }
  return out;
}

// ---------- (E) drift radar ----------

// The pre-edit hook (`yonk dupes --from-hook`) fires on the agent's Write
// call, after the model has already spent the tokens writing the copy. So
// the measure is what the warning adds to the context, next to what the
// copy cost to write.
function benchDupes(repo) {
  const r = yonk(repo, "dupes", "--all", "--no-branches", "--no-cache", "--json");
  let doc;
  try { doc = JSON.parse(r.out); } catch { return { groups: 0, examples: [] }; }
  const groups = doc.groups ?? [];
  const examples = [];
  for (const g of groups.slice(0, 20)) {
    const ms = g.members ?? [];
    if (ms.length < 2) continue;
    const b = ms[1];
    let dupText;
    try {
      dupText = readLines(repo, b.path).slice(b.start_line - 1, b.end_line).join("\n");
    } catch {
      continue;
    }
    const ext = path.extname(b.path);
    const payload = JSON.stringify({
      hook_event_name: "PreToolUse",
      cwd: repo,
      tool_name: "Write",
      tool_input: { file_path: path.join(repo, path.dirname(b.path), `yonk_bench_new${ext}`), content: dupText },
    });
    const h = yonk(repo, "dupes", "--from-hook", "--no-cache", "--no-branches", { input: payload });
    let ctx = "";
    try { ctx = JSON.parse(h.out).hookSpecificOutput?.additionalContext ?? ""; } catch {}
    examples.push({ duplicate: `${b.path}::${b.name}`, warned: ctx !== "", warning: tok(ctx), duplicate_written: tok(toolCall({ file_path: b.path, content: dupText })) });
  }
  return { groups: groups.length, examples };
}

// ---------- (F) fixed overhead ----------

function benchOverhead(yonkRoot, anyRepo) {
  const read = (p) => { try { return fs.readFileSync(path.join(yonkRoot, p), "utf8"); } catch { return ""; } };
  const skill = read("integrations/claude-code/skills/yonk/SKILL.md");
  const desc = (skill.match(/^description:\s*(.*)$/m) ?? [])[1] ?? "";
  const snippet = read("integrations/agents-md/AGENTS.snippet.md");
  const init = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "bench", version: "0" } } });
  const list = JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} });
  const m = run(args.yonk, ["mcp"], { cwd: anyRepo, input: `${init}\n${list}\n` });
  let tools = [];
  for (const l of m.out.split("\n")) {
    try { const j = JSON.parse(l); if (j.id === 2) tools = j.result?.tools ?? []; } catch {}
  }
  return {
    skill_description: tok(desc),
    skill_body: tok(skill),
    agents_md_snippet: tok(snippet),
    mcp_tools: tools.length,
    mcp_tool_definitions: tok(JSON.stringify(tools)),
  };
}

// ---------- main ----------

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "yonk-tokens-"));
const yonkRoot = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..", "..");
const result = {
  schema: "yonk/bench-tokens",
  schema_version: 1,
  date: new Date().toISOString(),
  yonk_version: run(args.yonk, ["--version"]).out.trim(),
  yonk_commit: (() => { try { return git(yonkRoot, "rev-parse", "--short=10", "HEAD").trim(); } catch { return null; } })(),
  tokenizers: ["o200k_base (js-tiktoken 1.0.21)", "anthropic (@anthropic-ai/tokenizer 0.0.4)"],
  settings: { merges: args.merges, sample: args.sample, context_sample: args.contextSample, refactor_sample: args.refactorSample },
  repos: [],
};

const all = { conflicts: [], reads: [], edits: [], context: [], refactor: [], dupes: [] };
for (const repo of args.repos) {
  const name = (() => {
    try { return git(repo, "remote", "get-url", "origin").trim().replace(/^.*github\.com[/:]/, "").replace(/\.git$/, ""); } catch { return path.basename(repo); }
  })();
  const head = git(repo, "rev-parse", "--short=10", "HEAD").trim();
  log(`== ${name} (${head})`);
  const t0 = Date.now();
  log("   conflicts");
  const conf = benchConflicts(repo, tmp);
  const files = codeFiles(repo);
  const fns = functions(repo, files);
  log(`   ${files.length} code files, ${fns.length} functions; reads and edits`);
  const { reads, edits } = benchReadsAndEdits(repo, sample(fns, args.sample));
  log("   context");
  const context = benchContext(repo, sample(fns, args.contextSample));
  log("   refactor");
  const refactor = benchRefactor(repo, sample(fns.filter((f) => f.top), args.refactorSample * 4)).slice(0, args.refactorSample);
  log("   dupes");
  const dupes = benchDupes(repo);
  result.repos.push({
    repo: name,
    head,
    code_files: files.length,
    functions: fns.length,
    merges: conf.merges,
    conflicted_merges: conf.conflicted_merges,
    conflicted_files: conf.files.length,
    yonk_clean: conf.files.filter((f) => f.yonk === "clean").length,
    skipped_files: conf.skipped,
    conflicted_without_markers: conf.noMarkers.length,
    seconds: Math.round((Date.now() - t0) / 1000),
  });
  const tag = (xs) => xs.map((x) => ({ repo: name, ...x }));
  all.conflicts.push(...tag(conf.files));
  all.reads.push(...tag(reads));
  all.edits.push(...tag(edits));
  all.context.push(...tag(context));
  all.refactor.push(...tag(refactor));
  all.dupes.push(...tag(dupes.examples));
  result.repos.at(-1).dupe_groups = dupes.groups;
}

// (A) conflicts
{
  const removed = all.conflicts.filter((f) => f.yonk === "clean");
  const flat = (f) => ({
    read_hunks: f.git.read_hunks,
    read_file: f.git.read_file,
    write: f.git.write,
    low: add(f.git.read_hunks, f.git.write),
    high: add(f.git.read_file, f.git.write),
  });
  const byKind = {};
  for (const f of removed) (byKind[f.kind] ??= []).push(flat(f));
  const both = all.conflicts.filter((f) => f.yonk === "conflict");
  const allGit = all.conflicts.map((f) => add(f.git.read_hunks, f.git.write));
  const allYonk = all.conflicts.map((f) => (f.yonk === "clean" ? ZERO : f.yonk === "conflict" ? add(f.yonk_cost.read_hunks, f.yonk_cost.write) : add(f.git.read_hunks, f.git.write)));
  result.conflicts = {
    conflicted_files: all.conflicts.length,
    removed_by_yonk: removed.length,
    yonk_errors: all.conflicts.filter((f) => f.yonk === "error").length,
    removed: summarize(removed.map(flat), ["read_hunks", "read_file", "write", "low", "high"]),
    removed_by_kind: Object.fromEntries(Object.entries(byKind).map(([k, xs]) => [k, summarize(xs, ["low", "high"])])),
    still_conflicted: {
      files: both.length,
      git_hunk_tokens: sum(both.map((f) => add(f.git.read_hunks, f.git.write))),
      yonk_hunk_tokens: sum(both.map((f) => add(f.yonk_cost.read_hunks, f.yonk_cost.write))),
    },
    all_conflicted_files: {
      git_low: sum(allGit),
      yonk_low: sum(allYonk),
      saved_share: ratio(add(sum(allGit), sum(allYonk).map((x) => -x)), sum(allGit)),
    },
  };
}

// (B) edits
{
  const e = all.edits;
  const s = summarize(e, ["sr_whole", "sr_small", "yonk_edit", "yonk_patch", "retry"]);
  result.edits = {
    ...s,
    yonk_vs_sr_whole: ratio(s.totals.yonk_edit, s.totals.sr_whole),
    yonk_vs_sr_small: ratio(s.totals.yonk_edit, s.totals.sr_small),
    sr_whole_not_unique: e.filter((x) => !x.whole_unique).length,
    tabs_drift_fails: e.filter((x) => x.tabs_drift_fails).length,
    dedent_drift_fails: e.filter((x) => x.dedent_drift_fails).length,
    yonk_patch_vs_sr_small: ratio(s.totals.yonk_patch, s.totals.sr_small),
    patch_window_found: e.filter((x) => x.patch_found).length,
    patch_wrong: e.filter((x) => x.patch_wrong).length,
    patch_tabs_drift_fails: e.filter((x) => x.patch_tabs_drift_fails).length,
    patch_dedent_drift_fails: e.filter((x) => x.patch_dedent_drift_fails).length,
  };
}

// (C) reads
{
  const s = summarize(all.reads, ["read_file", "read_range", "yonk_show"]);
  result.reads = {
    ...s,
    yonk_show_vs_read_file: ratio(s.totals.yonk_show, s.totals.read_file),
    yonk_show_vs_read_range: ratio(s.totals.yonk_show, s.totals.read_range),
    median_file_lines: median(all.reads.map((r) => r.file_lines)),
    median_fn_lines: median(all.reads.map((r) => r.fn_lines)),
  };
  const c = summarize(all.context, ["baseline", "yonk_context"]);
  result.context = { ...c, yonk_vs_baseline: ratio(c.totals.yonk_context, c.totals.baseline) };
}

// (D) refactor
{
  const r = all.refactor.map((x) => ({
    ...x,
    sr_total: add(x.find_uses, x.sr_edits),
    sr_total_with_reads: add(add(x.find_uses, x.sr_edits), x.read_touched_files),
    replace_all_total: add(x.find_uses, x.sr_replace_all),
  }));
  const s = summarize(r, ["find_uses", "sr_edits", "read_touched_files", "sr_total", "sr_total_with_reads", "replace_all_total", "yonk_refactor"]);
  result.refactor = {
    ...s,
    // Edits a rename takes: the "4 edits" of the README's rename row.
    median_sites: median(r.map((x) => x.sites)),
    sites_total: r.reduce((n, x) => n + x.sites, 0),
    sr_calls_total: r.reduce((n, x) => n + x.sr_calls, 0),
    renames_where_grep_finds_more: r.filter((x) => x.grep_word_matches > x.sites).length,
    yonk_vs_sr: ratio(s.totals.yonk_refactor, s.totals.sr_total),
    yonk_vs_sr_with_reads: ratio(s.totals.yonk_refactor, s.totals.sr_total_with_reads),
    yonk_vs_replace_all: ratio(s.totals.yonk_refactor, s.totals.replace_all_total),
  };
}

// (E) dupes
result.dupes = {
  groups: result.repos.reduce((n, r) => n + r.dupe_groups, 0),
  warned: all.dupes.filter((d) => d.warned).length,
  ...summarize(all.dupes.filter((d) => d.warned), ["warning", "duplicate_written"]),
};

// (F) overhead
result.overhead = benchOverhead(yonkRoot, args.repos[0]);
const json = JSON.stringify(result, null, 1) + "\n";
if (args.items) fs.writeFileSync(args.items, JSON.stringify(all) + "\n");
if (args.out) fs.writeFileSync(args.out, json);
else process.stdout.write(json);
fs.rmSync(tmp, { recursive: true, force: true });
log("done");
