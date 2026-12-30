// Tests for the yonk-cli npm wrapper. Run with: node --test npm/test/
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import { stage, platformKey, cargoVersion, parseArgs, PLATFORMS, COMPLETIONS } from "../scripts/stage.mjs";

const require = createRequire(import.meta.url);
const NPM_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SHIM = path.join(NPM_DIR, "yonk-cli", "bin", "yonk.js");
const shim = require(SHIM);
const HOST_KEY = `${process.platform}-${process.arch}`;
const POSIX_ONLY = process.platform === "win32" ? "fake binaries are shell scripts" : false;
const HOST_SUPPORTED = HOST_KEY in shim.PLATFORMS ? false : `no prebuilt package for ${HOST_KEY}`;

function tmpdir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "yonk-npm-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

// A stand-in for the real binary: prints a version, echoes args, exits with $YONK_FAKE_EXIT.
function fakeBinary(file) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(
    file,
    '#!/bin/sh\nif [ "$1" = "--version" ]; then echo "yonk 0.0.1"; else echo "args: $*"; fi\nexit ${YONK_FAKE_EXIT:-0}\n',
  );
  fs.chmodSync(file, 0o755);
  return file;
}

// Lays out node_modules/yonk-cli plus the host's platform package, as npm would.
function install(root, { withPlatform = true } = {}) {
  const nm = path.join(root, "node_modules");
  const shimDir = path.join(nm, "yonk-cli", "bin");
  fs.mkdirSync(shimDir, { recursive: true });
  fs.copyFileSync(SHIM, path.join(shimDir, "yonk.js"));
  if (withPlatform) {
    const pkg = path.join(nm, "@yonk", HOST_KEY);
    fakeBinary(path.join(pkg, "bin", shim.binaryName(process.platform)));
    fs.writeFileSync(path.join(pkg, "package.json"), JSON.stringify({ name: `@yonk/${HOST_KEY}`, version: "0.0.1" }));
  }
  return path.join(shimDir, "yonk.js");
}

function run(script, args, env = {}) {
  const e = { ...process.env, ...env };
  delete e.YONK_BINARY;
  if (env.YONK_BINARY) e.YONK_BINARY = env.YONK_BINARY;
  return spawnSync(process.execPath, [script, ...args], { encoding: "utf8", env: e });
}

// Acceptance criterion: `node .../bin/yonk.js --version` works when the binary is at the expected path.
test("shim runs --version from the installed platform package", { skip: POSIX_ONLY || HOST_SUPPORTED }, (t) => {
  const script = install(tmpdir(t));
  const r = run(script, ["--version"]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), "yonk 0.0.1");
});

test("shim forwards arguments and the exit code", { skip: POSIX_ONLY || HOST_SUPPORTED }, (t) => {
  const script = install(tmpdir(t));
  const r = run(script, ["setup", "--dry-run"], { YONK_FAKE_EXIT: "3" });
  assert.equal(r.status, 3);
  assert.equal(r.stdout.trim(), "args: setup --dry-run");
});

test("shim explains a missing platform package instead of crashing", { skip: HOST_SUPPORTED }, (t) => {
  const script = install(tmpdir(t), { withPlatform: false });
  const r = run(script, ["--version"]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, new RegExp(`@yonk/${HOST_KEY} is not installed`));
  assert.match(r.stderr, /cargo install yonk/);
});

test("YONK_BINARY overrides the platform package", { skip: POSIX_ONLY }, (t) => {
  const dir = tmpdir(t);
  const script = install(dir, { withPlatform: false });
  const bin = fakeBinary(path.join(dir, "custom", "yonk"));
  const r = run(script, ["--version"], { YONK_BINARY: bin });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), "yonk 0.0.1");

  const missing = run(script, ["--version"], { YONK_BINARY: path.join(dir, "nope") });
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /no file exists there/);

  // A relative path resolves against the working directory, never via PATH.
  assert.equal(shim.findBinary("linux", "x64", { YONK_BINARY: path.relative(process.cwd(), bin) }), bin);
  assert.throws(() => shim.findBinary("linux", "x64", { YONK_BINARY: dir }), /no file exists there/);
});

// Bead yonk-5s5v: Windows ARM64 resolves to its own platform package.
test("findBinary picks @yonk/win32-arm64 on Windows ARM64", () => {
  assert.equal(shim.PLATFORMS["win32-arm64"], "@yonk/win32-arm64");
  assert.equal(shim.binaryName("win32"), "yonk.exe");
  assert.throws(() => shim.findBinary("win32", "arm64", {}), /@yonk\/win32-arm64 is not installed/);
});

test("findBinary rejects unsupported platforms with a clear message", () => {
  assert.throws(() => shim.findBinary("freebsd", "x64", {}), /no prebuilt binary for freebsd-x64/);
  assert.throws(() => shim.findBinary("linux", "ia32", {}), /no prebuilt binary for linux-ia32/);
});

test("shim, main package and stage script agree on the platform list", () => {
  const main = JSON.parse(fs.readFileSync(path.join(NPM_DIR, "yonk-cli", "package.json"), "utf8"));
  const expected = ["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64", "win32-arm64", "win32-x64"];
  assert.deepEqual(Object.keys(shim.PLATFORMS).sort(), expected);
  assert.deepEqual(Object.keys(PLATFORMS).sort(), expected);
  assert.deepEqual(Object.keys(main.optionalDependencies).sort(), expected.map((k) => `@yonk/${k}`));
  for (const v of Object.values(main.optionalDependencies)) assert.equal(v, main.version);
  assert.equal(main.name, "yonk-cli");
  assert.equal(main.bin.yonk, "bin/yonk.js");
  assert.equal(main.version, cargoVersion(), "npm version must match the workspace Cargo.toml");
});

test("platformKey maps npm keys and Rust triples", () => {
  const cases = [
    ["linux-x64", "linux-x64"],
    ["x86_64-unknown-linux-gnu", "linux-x64"],
    ["x86_64-unknown-linux-musl", "linux-x64"],
    ["aarch64-unknown-linux-musl", "linux-arm64"],
    ["x86_64-apple-darwin", "darwin-x64"],
    ["aarch64-apple-darwin", "darwin-arm64"],
    ["x86_64-pc-windows-msvc", "win32-x64"],
    ["aarch64-pc-windows-msvc", "win32-arm64"],
    ["win32-arm64", "win32-arm64"],
  ];
  for (const [input, want] of cases) assert.equal(platformKey(input), want, input);
  for (const bad of ["i686-unknown-linux-gnu", "i686-pc-windows-msvc", "x86_64-unknown-freebsd", "nonsense"]) {
    assert.throws(() => platformKey(bad), /unknown target/, bad);
  }
});

test("stage writes platform packages with os, cpu and version", (t) => {
  const dir = tmpdir(t);
  const linux = fakeBinary(path.join(dir, "build", "linux", "yonk"));
  const win = fakeBinary(path.join(dir, "build", "win", "yonk.exe"));
  const out = path.join(dir, "dist");
  const written = stage({
    version: "1.2.3",
    outDir: out,
    binaries: { "x86_64-unknown-linux-musl": linux, "win32-x64": win },
  });
  assert.deepEqual(written.map((d) => path.basename(d)), ["linux-x64", "win32-x64", "yonk-cli"]);

  const lp = JSON.parse(fs.readFileSync(path.join(out, "linux-x64", "package.json"), "utf8"));
  assert.equal(lp.name, "@yonk/linux-x64");
  assert.equal(lp.version, "1.2.3");
  assert.deepEqual(lp.os, ["linux"]);
  assert.deepEqual(lp.cpu, ["x64"]);
  assert.deepEqual(lp.files, ["bin/yonk", "LICENSE"]);
  assert.ok(fs.existsSync(path.join(out, "linux-x64", "bin", "yonk")));
  if (process.platform !== "win32") {
    assert.equal(fs.statSync(path.join(out, "linux-x64", "bin", "yonk")).mode & 0o111, 0o111);
  }

  const wp = JSON.parse(fs.readFileSync(path.join(out, "win32-x64", "package.json"), "utf8"));
  assert.deepEqual([wp.os, wp.cpu, wp.files], [["win32"], ["x64"], ["bin/yonk.exe", "LICENSE"]]);
  assert.ok(fs.existsSync(path.join(out, "win32-x64", "bin", "yonk.exe")));

  const mp = JSON.parse(fs.readFileSync(path.join(out, "yonk-cli", "package.json"), "utf8"));
  assert.equal(mp.version, "1.2.3");
  // The MCP registry checks mcpName in the published package.json.
  assert.equal(mp.mcpName, "io.github.kaiserarg/yonk");
  assert.equal(Object.keys(mp.optionalDependencies).length, 6);
  for (const v of Object.values(mp.optionalDependencies)) assert.equal(v, "1.2.3");
  assert.ok(fs.existsSync(path.join(out, "yonk-cli", "bin", "yonk.js")));
});

test("staged packages run end to end through the shim", { skip: POSIX_ONLY || HOST_SUPPORTED }, (t) => {
  const dir = tmpdir(t);
  const out = path.join(dir, "dist");
  stage({ version: "0.0.1", outDir: out, binaries: { [HOST_KEY]: fakeBinary(path.join(dir, "yonk")) } });
  const nm = path.join(dir, "app", "node_modules");
  fs.mkdirSync(path.join(nm, "@yonk"), { recursive: true });
  fs.cpSync(path.join(out, "yonk-cli"), path.join(nm, "yonk-cli"), { recursive: true });
  fs.cpSync(path.join(out, HOST_KEY), path.join(nm, "@yonk", HOST_KEY), { recursive: true });
  const r = run(path.join(nm, "yonk-cli", "bin", "yonk.js"), ["--version"]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), "yonk 0.0.1");
});

test("stage rejects bad input", (t) => {
  const dir = tmpdir(t);
  const bin = fakeBinary(path.join(dir, "yonk"));
  const out = path.join(dir, "dist");
  assert.throws(() => stage({ version: "1.2", outDir: out, binaries: { "linux-x64": bin } }), /invalid version/);
  assert.throws(() => stage({ version: "1.2.3", outDir: out, binaries: {} }), /no binaries/);
  assert.throws(() => stage({ version: "1.2.3", outDir: out, binaries: { "linux-x64": path.join(dir, "missing") } }), /binary not found/);
  assert.throws(
    () => stage({ version: "1.2.3", outDir: out, binaries: { "linux-x64": bin, "x86_64-unknown-linux-gnu": bin } }),
    /two binaries given for linux-x64/,
  );
  const src = path.join(NPM_DIR, "yonk-cli");
  assert.throws(() => stage({ version: "1.2.3", outDir: NPM_DIR, binaries: { "linux-x64": bin } }), /would overwrite the source/);
  assert.ok(fs.existsSync(path.join(src, "package.json")), "source package must survive");
  assert.equal(fs.existsSync(path.join(NPM_DIR, "linux-x64")), false, "nothing written on error");
});

test("parseArgs reads version, out dir and target=binary pairs", () => {
  const o = parseArgs(["--version", "2.0.0", "--out", "/tmp/x", "linux-x64=/b/yonk"]);
  assert.equal(o.version, "2.0.0");
  assert.equal(o.outDir, path.resolve("/tmp/x"));
  assert.deepEqual(o.binaries, { "linux-x64": path.resolve("/b/yonk") });
  assert.equal(parseArgs([]).version, cargoVersion());
  assert.throws(() => parseArgs(["--bogus"]), /unexpected argument/);
  assert.throws(() => parseArgs(["--version"]), /needs a value/);
});

// Bead yonk-ov4x: the main package ships the completion scripts.
test("stage ships completion scripts from --completions-from", { skip: POSIX_ONLY }, (t) => {
  const dir = tmpdir(t);
  const bin = fakeBinary(path.join(dir, "yonk"));
  const out = path.join(dir, "dist");
  stage({ version: "1.2.3", outDir: out, binaries: { "linux-x64": bin }, completionsFrom: bin });
  const main = path.join(out, "yonk-cli");
  for (const [shell, file] of Object.entries(COMPLETIONS)) {
    assert.equal(fs.readFileSync(path.join(main, "completions", file), "utf8"), `args: completions ${shell}\n`);
  }
  assert.deepEqual(Object.keys(COMPLETIONS), ["bash", "zsh", "fish", "powershell"]);
  const mp = JSON.parse(fs.readFileSync(path.join(main, "package.json"), "utf8"));
  for (const file of Object.values(COMPLETIONS)) assert.ok(mp.files.includes(`completions/${file}`), file);
  assert.ok(mp.files.includes("bin/yonk.js"));

  // Without it, no completions directory and the source `files` list.
  const plain = path.join(dir, "plain");
  stage({ version: "1.2.3", outDir: plain, binaries: { "linux-x64": bin } });
  assert.equal(fs.existsSync(path.join(plain, "yonk-cli", "completions")), false);
  const src = JSON.parse(fs.readFileSync(path.join(NPM_DIR, "yonk-cli", "package.json"), "utf8"));
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(plain, "yonk-cli", "package.json"), "utf8")).files, [...src.files, "LICENSE"]);
});

// Every package carries our licence and, as staged by the release, the
// licences of the crates in the binary.
test("stage puts the licence files into every package", (t) => {
  const dir = tmpdir(t);
  const bin = fakeBinary(path.join(dir, "yonk"));
  const third = path.join(dir, "third.txt");
  fs.writeFileSync(third, "their licences\n");
  const out = path.join(dir, "dist");
  const o = parseArgs(["--third-party", third, "--out", out, `linux-x64=${bin}`, `darwin-arm64=${bin}`]);
  for (const pkg of stage(o)) {
    const { files } = JSON.parse(fs.readFileSync(path.join(pkg, "package.json"), "utf8"));
    assert.ok(files.includes("LICENSE") && files.includes("THIRD_PARTY_LICENSES.txt"), pkg);
    assert.equal(
      fs.readFileSync(path.join(pkg, "LICENSE"), "utf8"),
      fs.readFileSync(path.join(NPM_DIR, "..", "LICENSE"), "utf8"),
    );
    assert.equal(fs.readFileSync(path.join(pkg, "THIRD_PARTY_LICENSES.txt"), "utf8"), "their licences\n");
  }
  assert.throws(
    () => stage({ ...o, outDir: path.join(dir, "none"), thirdParty: path.join(dir, "missing") }),
    /licence file not found/,
  );
  assert.equal(fs.existsSync(path.join(dir, "none")), false, "nothing written on error");
});

test("stage fails before writing when the completions binary fails", { skip: POSIX_ONLY }, (t) => {
  const dir = tmpdir(t);
  const bin = fakeBinary(path.join(dir, "yonk"));
  const bad = path.join(dir, "bad");
  fs.writeFileSync(bad, "#!/bin/sh\necho nope >&2\nexit 2\n");
  fs.chmodSync(bad, 0o755);
  const out = path.join(dir, "dist");
  assert.throws(
    () => stage({ version: "1.2.3", outDir: out, binaries: { "linux-x64": bin }, completionsFrom: bad }),
    /completions bash failed \(exit 2\): nope/,
  );
  assert.equal(fs.existsSync(out), false, "nothing written on error");
  assert.throws(
    () => stage({ version: "1.2.3", outDir: out, binaries: { "linux-x64": bin }, completionsFrom: path.join(dir, "missing") }),
    /completions binary not found/,
  );
  assert.equal(parseArgs(["--completions-from", "/b/yonk"]).completionsFrom, path.resolve("/b/yonk"));
  assert.throws(() => parseArgs(["--completions-from"]), /needs a value/);
});

test("stage.mjs CLI fails cleanly on bad arguments", () => {
  const r = spawnSync(process.execPath, [path.join(NPM_DIR, "scripts", "stage.mjs"), "nonsense=/nope"], { encoding: "utf8" });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /stage: unknown target/);
  assert.match(r.stderr, /usage:/);
});

// The release workflow's `npm` job hardcodes the number of staged packages and
// the archives it unpacks; both must follow stage.mjs's PLATFORMS table, or a
// newly added platform fails (or is silently dropped from) the release.
test("release.yml's npm staging step matches the PLATFORMS table", () => {
  const workflow = fs.readFileSync(path.join(NPM_DIR, "..", ".github", "workflows", "release.yml"), "utf8");
  const start = workflow.indexOf("- name: Stage the npm packages from the archives");
  assert.notEqual(start, -1, "release.yml has no 'Stage the npm packages from the archives' step");
  const rest = workflow.slice(start + 1);
  const next = rest.search(/^\s*- name: /m);
  const step = next === -1 ? rest : rest.slice(0, next);

  // Every Rust triple the step extracts and passes to stage.mjs.
  const triples = [...step.matchAll(/for t in ([^;]+);/g)].flatMap((m) => m[1].replace(/\\\r?\n/g, " ").trim().split(/\s+/));
  assert.ok(triples.length > 0, "no `for t in ...;` target loops found in the staging step");
  const keys = triples.map((t) => platformKey(t));
  assert.equal(new Set(keys).size, keys.length, `duplicate targets in release.yml: ${triples.join(", ")}`);
  assert.deepEqual([...keys].sort(), Object.keys(PLATFORMS).sort(), "release.yml stages a different platform set than PLATFORMS");

  // One package per platform plus the main yonk-cli package.
  const counts = [...step.matchAll(/wc -l < npm-dirs\.txt\)" -eq (\d+)/g)].map((m) => Number(m[1]));
  assert.equal(counts.length, 1, "expected exactly one staged-package count check in the staging step");
  assert.equal(counts[0], Object.keys(PLATFORMS).length + 1, "release.yml's expected staged-package count is not PLATFORMS + 1");
  const message = step.match(/expected (\d+) staged packages/);
  assert.ok(message, "no 'expected N staged packages' error message in the staging step");
  assert.equal(Number(message[1]), counts[0], "the count check's error message disagrees with its number");
});
