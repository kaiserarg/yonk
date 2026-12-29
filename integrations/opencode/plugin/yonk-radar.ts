// OpenCode plugin: run `yonk radar` on the file an agent is about to edit and
// block the edit when another worktree, branch or live claim already changed
// it. The OpenCode counterpart of integrations/claude-code/hooks/yonk-radar.py
// (Claude Code and Codex): same radar call, same message, same environment.
//
// Plugin API used (OpenCode plugin docs, https://opencode.ai/v1/docs/plugins):
// a named export that is an async function of `{ directory, client, ... }`
// returning hooks; the `tool.execute.before` hook gets `(input, output)` with
// the tool name in `input.tool` and its arguments in `output.args`, and a
// thrown Error blocks the tool call with its message. Tool arguments
// (https://opencode.ai/v1/docs/tools): `apply_patch` puts its patch in
// `output.args.patchText`; `edit` and `write` name the file in
// `output.args.filePath`.
//
// Blocking is once per finding: the same edit retried against the same report
// goes through, so an agent that read the message is never stuck. Yonk merges
// edits to different functions of one file cleanly; the block is a heads-up.
//
// Environment:
//   YONK_RADAR_HOOK  `once` (default), `always` (block every retry) or `off`.
//   YONK_BIN         the yonk executable (default: `yonk` on PATH).
//
// Fails open: a file outside any git repository, a missing `yonk`, a radar
// error or a bug here never blocks an edit; a warning goes to the OpenCode log.
//
// This is the OpenCode 1.x plugin. OpenCode 2 does not run V1 plugins; use
// ../plugin-v2/yonk-radar.ts there (same checks, V2 plugin API).
//
// Only this one function is exported: OpenCode treats every export of a
// plugin file as a plugin. No dependencies beyond Node/Bun built-ins, and only
// erasable TypeScript, so `node --test` runs it without a build step.

// ---- radar core: begin (identical in plugin/yonk-radar.ts and plugin-v2/yonk-radar.ts;
// the tests check it, so change both copies together) ----

import { execFile } from "node:child_process";
import { existsSync, realpathSync, statSync } from "node:fs";
import * as path from "node:path";

type Json = any; // eslint-disable-line @typescript-eslint/no-explicit-any

interface Hit {
  source?: string;
  branch?: string;
  worktree?: string;
  agent?: string;
  entity?: string;
  kind?: string;
  change?: string;
  path?: string;
  uncommitted?: boolean;
  theirs?: string;
}

const SERVICE = "yonk-radar";
// V1 tools name the file in `filePath`, V2 tools in `path`; V1 calls the patch
// tool `apply_patch`, V2 calls it `patch`. Both take the patch in `patchText`.
const FILE_PATH_TOOLS = new Set(["edit", "write", "multiedit"]);
const PATCH_TOOLS = new Set(["apply_patch", "patch"]);
const PATCH_FILE_MARKERS = ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "];
const RADAR_TIMEOUT_MS = 20_000;
const THEIRS_LINES = 12;
const SEEN_MAX = 200;
const MAIN_BRANCHES = new Set(["main", "master", "trunk", "develop"]);

interface RunResult {
  code: number;
  stdout: string;
  stderr: string;
  missing: boolean;
  error?: string;
}

function run(cmd: string, args: string[], cwd: string): Promise<RunResult> {
  return new Promise((resolve) => {
    execFile(
      cmd,
      args,
      { cwd, timeout: RADAR_TIMEOUT_MS, maxBuffer: 16 * 1024 * 1024, windowsHide: true },
      (err: Json, stdout: Json, stderr: Json) => {
        const out = String(stdout ?? "");
        const errText = String(stderr ?? "");
        if (!err) return resolve({ code: 0, stdout: out, stderr: errText, missing: false });
        if (err.code === "ENOENT") {
          return resolve({ code: -1, stdout: out, stderr: errText, missing: true });
        }
        if (typeof err.code === "number") {
          return resolve({ code: err.code, stdout: out, stderr: errText, missing: false });
        }
        resolve({ code: -1, stdout: out, stderr: errText, missing: false, error: String(err.message ?? err) });
      },
    );
  });
}

/** Paths the tool call will change, or [] when it is not an edit. */
function editedPaths(tool: unknown, args: Json): string[] {
  if (!args || typeof args !== "object") return [];
  if (typeof tool !== "string") return [];
  if (PATCH_TOOLS.has(tool)) return patchPaths(args.patchText);
  if (FILE_PATH_TOOLS.has(tool)) {
    for (const p of [args.path, args.filePath]) {
      if (typeof p === "string" && p) return [p];
    }
  }
  return [];
}

/** Files an `apply_patch` patch changes, in order, without repeats. */
function patchPaths(patch: unknown): string[] {
  if (typeof patch !== "string") return [];
  const out: string[] = [];
  for (const raw of patch.split(/\r?\n/)) {
    // A marker in an added or removed line is file content, not a header.
    if (raw.startsWith("+") || raw.startsWith("-")) continue;
    const line = raw.trim();
    for (const marker of PATCH_FILE_MARKERS) {
      if (line.startsWith(marker)) {
        const p = line.slice(marker.length).trim();
        if (p && !out.includes(p)) out.push(p);
      }
    }
  }
  return out;
}

function existingDir(p: string): string | null {
  let d = p;
  for (;;) {
    try {
      if (statSync(d).isDirectory()) return d;
    } catch {
      // keep walking up
    }
    const parent = path.dirname(d);
    if (parent === d) return null;
    d = parent;
  }
}

function realDir(p: string): string {
  try {
    return realpathSync(p);
  } catch {
    return p;
  }
}

/** `file` relative to `top` with `/` separators, or null if outside. */
function repoRelative(top: string, file: string): string | null {
  // Resolve symlinks on the directory part only: the file may not exist yet.
  const dir = path.dirname(file);
  const real = path.join(existsSync(dir) ? realDir(dir) : dir, path.basename(file));
  const rel = path.relative(realDir(top), real);
  if (!rel || rel === ".." || rel.startsWith(".." + path.sep) || path.isAbsolute(rel)) return null;
  return rel.split(path.sep).join("/");
}

function hitTarget(h: Hit): string {
  if (h.entity) return h.kind ? `${h.kind} ${h.entity}` : h.entity;
  return `file ${h.path ?? "?"}`;
}

function describe(h: Hit): string {
  let change = h.change || "changed";
  if (change === "file") change = "changed";
  let place = `on ${h.branch || "?"}`;
  if (h.worktree) place += ` (${h.worktree})`;
  const pending = h.uncommitted ? ", uncommitted" : "";
  return `${change} ${hitTarget(h)} ${place} by ${h.agent || "?"}${pending}`;
}

function nextStep(h: Hit): string {
  const what = hitTarget(h);
  const agent = h.agent || "the other agent";
  const branch = h.branch || "the other branch";
  if (h.source === "claim") {
    return `${agent} claimed ${what}: run \`yonk who\` and coordinate with them, or work on something else until the claim is released.`;
  }
  if (MAIN_BRANCHES.has(branch) && !h.uncommitted) {
    return `${branch} already has a newer ${what}: merge it (\`git merge ${branch}\`) or rebase onto it, then make your edit on top.`;
  }
  if (h.uncommitted) {
    return `${agent} is editing ${what} right now (uncommitted): claim your target with \`yonk claim\` and coordinate before changing the same lines.`;
  }
  return `${branch} changed ${what}: if your edit overlaps, claim and coordinate with ${agent} (\`yonk who\`, \`yonk claim\`), or wait until ${branch} lands and merge main first.`;
}

function hitsOf(report: Json): Hit[] {
  return Array.isArray(report?.hits) ? report.hits.filter((h: unknown) => h && typeof h === "object") : [];
}

function message(rel: string, report: Json): string {
  const hits = hitsOf(report);
  const lines = [`yonk radar: ${rel} is changed elsewhere; coordinate before editing.`, ""];
  for (const h of hits) {
    lines.push("  " + describe(h));
    if (typeof h.theirs === "string" && h.theirs) {
      const body = h.theirs.split("\n");
      if (body[body.length - 1] === "") body.pop();
      for (const l of body.slice(0, THEIRS_LINES)) lines.push("    | " + l);
      if (body.length > THEIRS_LINES) lines.push(`    | ... (${body.length - THEIRS_LINES} more lines)`);
    }
  }
  lines.push("", "Suggested next step:");
  const steps: string[] = [];
  for (const h of hits) {
    const s = nextStep(h);
    if (!steps.includes(s)) steps.push(s);
  }
  for (const s of steps) lines.push("  - " + s);
  lines.push(
    "",
    "Yonk merges edits to different functions of one file cleanly. If your edit does not touch the code above, retry it and it will go through.",
  );
  return lines.join("\n") + "\n";
}

function fingerprint(session: string, top: string, rel: string, report: Json): string {
  const keys = ["source", "branch", "entity", "kind", "change", "uncommitted", "theirs", "agent"] as const;
  const hits = hitsOf(report)
    .map((h) => JSON.stringify(keys.map((k) => h[k] ?? null)))
    .sort();
  return JSON.stringify([session, top, rel, hits]);
}

type Log = (level: "warn" | "info", msg: string) => Promise<void>;

/**
 * The pre-edit check: resolves when the tool call may run and throws radar's
 * message to block it. `base` resolves relative paths; `log` gets warnings.
 */
function radar(base: string, log: Log): (tool: unknown, args: Json, session: unknown) => Promise<void> {
  // Findings already shown, for `once` mode (per OpenCode process).
  const seen: string[] = [];

  /** The block message for one file, or null to let the edit through. */
  async function check(file: string, session: string, mode: string): Promise<string | null> {
    const abs = path.resolve(base, file);
    const start = existingDir(path.dirname(abs));
    if (!start) return null;
    const git = await run("git", ["-C", start, "rev-parse", "--show-toplevel"], start);
    if (git.code !== 0) return null;
    const top = git.stdout.split(/\r?\n/)[0];
    if (!top) return null;
    const rel = repoRelative(top, abs);
    if (!rel) return null;

    const yonk = process.env.YONK_BIN || "yonk";
    const res = await run(yonk, ["radar", "--json", rel], top);
    if (res.missing) {
      await log("warn", `\`${yonk}\` not found; install Yonk to get pre-edit radar checks. Allowing the edit.`);
      return null;
    }
    if (res.error) {
      await log("warn", `could not run yonk radar: ${res.error}. Allowing the edit.`);
      return null;
    }
    if (res.code !== 0 && res.code !== 2) {
      await log("warn", `yonk radar failed (exit ${res.code}): ${res.stderr.trim()}. Allowing the edit.`);
      return null;
    }
    let report: Json;
    try {
      report = JSON.parse(res.stdout);
    } catch {
      await log("warn", "yonk radar printed no JSON report. Allowing the edit.");
      return null;
    }
    if (!report || typeof report !== "object" || Array.isArray(report)) return null;
    for (const w of Array.isArray(report.warnings) ? report.warnings : []) {
      await log("warn", `warning: ${w}`);
    }
    if (res.code !== 2 || report.clear !== false) return null;
    if (mode !== "always") {
      const fp = fingerprint(session, top, rel, report);
      if (seen.includes(fp)) return null;
      seen.push(fp);
      if (seen.length > SEEN_MAX) seen.shift();
    }
    return message(rel, report);
  }

  return async (tool, args, session) => {
    let blocks: string[] = [];
    try {
      const mode = (process.env.YONK_RADAR_HOOK || "once").trim().toLowerCase();
      if (mode === "off") return;
      const paths = editedPaths(tool, args);
      const sid = typeof session === "string" ? session : "";
      for (const p of paths) {
        const msg = await check(p, sid, mode);
        if (msg) blocks.push(msg);
      }
    } catch (err) {
      // A bug here must never block an edit.
      blocks = [];
      try {
        await log("warn", `internal error, allowing the edit: ${String((err as Error)?.message ?? err)}`);
      } catch {
        // logging must not block either
      }
    }
    if (blocks.length) throw new Error(blocks.join("\n"));
  };
}
// ---- radar core: end ----

interface Ctx {
  directory?: string;
  worktree?: string;
  client?: Json;
}

export const YonkRadar = async (ctx: Ctx) => {
  const base = typeof ctx?.directory === "string" && ctx.directory ? ctx.directory : process.cwd();

  async function log(level: "warn" | "info", msg: string): Promise<void> {
    try {
      const app = ctx?.client?.app;
      if (app && typeof app.log === "function") {
        await app.log({ body: { service: SERVICE, level, message: msg } });
        return;
      }
    } catch {
      // fall through to stderr
    }
    console.warn(`${SERVICE}: ${msg}`);
  }

  const before = radar(base, log);
  return {
    "tool.execute.before": async (input: Json, output: Json): Promise<void> => {
      await before(input?.tool, output?.args, input?.sessionID);
    },
  };
};
