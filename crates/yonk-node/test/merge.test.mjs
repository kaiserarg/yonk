// node --test crates/yonk-node/test/merge.test.mjs
//
// Loads the napi addon and checks it merges exactly like the `yonk` CLI.
// Builds both with cargo first, unless YONK_NODE_ADDON and YONK_BIN point at
// prebuilt files.

import { test, before } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const crateDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const root = join(crateDir, "..", "..");
const targetDir = process.env.CARGO_TARGET_DIR ?? join(root, "target");

const libName = {
  darwin: "libyonk_node.dylib",
  win32: "yonk_node.dll",
}[process.platform] ?? "libyonk_node.so";
const exe = process.platform === "win32" ? "yonk.exe" : "yonk";

let yonk;
let yonkBin;

function cargo(...args) {
  const r = spawnSync("cargo", args, { cwd: root, stdio: "inherit" });
  assert.equal(r.status, 0, `cargo ${args.join(" ")} failed`);
}

before(() => {
  let addon = process.env.YONK_NODE_ADDON;
  if (!addon) {
    cargo("build", "-p", "yonk-node", "--features", "napi");
    addon = join(targetDir, "debug", libName);
  }
  yonkBin = process.env.YONK_BIN;
  if (!yonkBin) {
    cargo("build", "-p", "yonk");
    yonkBin = join(targetDir, "debug", exe);
  }
  assert.ok(existsSync(addon), `addon not found at ${addon}`);
  const mod = { exports: {} };
  process.dlopen(mod, addon);
  yonk = mod.exports;
});

/** The `ts <name>` code blocks of the crate README. */
function readmeExample() {
  const readme = readFileSync(join(crateDir, "README.md"), "utf8").replace(/\r\n/g, "\n");
  const block = (name) => {
    const m = readme.match(new RegExp("```ts " + name + "\\n([\\s\\S]*?)```"));
    assert.ok(m, `README has no \`ts ${name}\` block`);
    return m[1];
  };
  return { base: block("base"), ours: block("ours"), theirs: block("theirs") };
}

/** Run `yonk merge --conflict-style <style> -o out` on the three versions. */
function cliMerge({ base, ours, theirs }, path, style = "merge") {
  const dir = mkdtempSync(join(tmpdir(), "yonk-node-"));
  try {
    const f = (name, text) => {
      const p = join(dir, name);
      writeFileSync(p, text);
      return p;
    };
    const out = join(dir, "out");
    const r = spawnSync(
      yonkBin,
      ["merge", "--conflict-style", style, "-o", out,
        f("base", base), f("ours", ours), f("theirs", theirs), path],
      { cwd: dir, env: { ...process.env, YONK_STATS: "0" }, encoding: "utf8" },
    );
    assert.ok(r.status === 0 || r.status === 1, `yonk merge failed: ${r.stderr}`);
    return { text: readFileSync(out, "utf8"), clean: r.status === 0 };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("merges the README example identically to the CLI", () => {
  const ex = readmeExample();
  const got = yonk.merge({ ...ex, path: "src/math.ts" });
  const cli = cliMerge(ex, "src/math.ts");
  assert.equal(got.text, cli.text);
  assert.equal(got.clean, cli.clean);
  assert.equal(got.clean, true);
  assert.equal(got.conflicts, 0);
  assert.equal(got.report.strategy, "entity");
  assert.deepEqual(got.report.entities, { total: 3, ours: 1, theirs: 1, both: 0, conflicted: 0 });
  assert.match(got.text, /function sub/);
  assert.match(got.text, /function mul/);
});

test("conflicts match the CLI in every conflict style", () => {
  const base = "def f():\n    return 1\n";
  const versions = { base, ours: "def f():\n    return 2\n", theirs: "def f():\n    return 3\n" };
  for (const style of ["merge", "diff3", "zdiff3"]) {
    const got = yonk.merge({ ...versions, path: "m.py", conflictStyle: style });
    const cli = cliMerge(versions, "m.py", style);
    assert.equal(got.text, cli.text, style);
    assert.equal(got.clean, false);
    assert.equal(cli.clean, false);
    assert.equal(got.conflicts, 1);
  }
});

test("unsupported languages fall back to the line merge, like the CLI", () => {
  const versions = { base: "a\nb\nc\n", ours: "A\nb\nc\n", theirs: "a\nb\nC\n" };
  const got = yonk.merge({ ...versions, path: "notes.txt" });
  assert.equal(got.text, cliMerge(versions, "notes.txt").text);
  assert.equal(got.report.strategy, "line:unsupported-language");
  assert.equal(got.report.fallbackReason, "unsupported-language");
});

test("parseEntities lists top-level entities", () => {
  const { ours } = readmeExample();
  const named = yonk.parseEntities(ours, "src/math.ts").filter((e) => e.kind !== "interstitial");
  assert.deepEqual(named.map((e) => [e.kind, e.name, e.startLine, e.endLine]), [
    ["function", "add", 1, 3],
    ["function", "sub", 5, 7],
  ]);
  assert.equal(ours.slice(named[1].start, named[1].end).trimEnd().split("\n")[0],
    "export function sub(a: number, b: number): number {");
});

test("invalid input throws an Error with a code, never crashes", () => {
  const cases = [
    [() => yonk.merge({ base: "", ours: "", theirs: "", path: "a.ts", conflictStyle: "nope" }),
      "YONK_INVALID_CONFLICT_STYLE"],
    [() => yonk.merge({ base: "", ours: "", theirs: "", path: "a.ts", markerSize: 1_000_000 }),
      "YONK_INVALID_MARKER_SIZE"],
    [() => yonk.parseEntities("x = 1\n", "notes.txt"), "YONK_UNSUPPORTED_LANGUAGE"],
    [() => yonk.parseEntities("x = 1\n", ""), "YONK_EMPTY_PATH"],
  ];
  for (const [call, code] of cases) {
    assert.throws(call, (e) => e instanceof Error && e.code === code, code);
  }
  // Wrong types are napi conversion errors, still plain thrown Errors.
  assert.throws(() => yonk.merge({ base: 1 }), Error);
  assert.throws(() => yonk.parseEntities(null, "a.ts"), Error);
});
