// Tests for the yonk-node npm packaging: the loader, stage-node.mjs and
// build-node.mjs. Pure Node, offline, no Rust build. The last test loads a
// real addon through the package when one is already built (YONK_NODE_ADDON,
// or target/debug/libyonk_node.* from `cargo build -p yonk-node --features
// napi`) and is skipped otherwise.
// Run with: node --test npm/test/
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import { stageNode, nodePlatformKey, parseArgs as stageArgs, PLATFORMS } from "../scripts/stage-node.mjs";
import { plan, cdylibName, parseArgs as buildArgs } from "../scripts/build-node.mjs";
import { cargoVersion } from "../scripts/stage.mjs";

const require = createRequire(import.meta.url);
const NPM_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const REPO_DIR = path.resolve(NPM_DIR, "..");
const MAIN_DIR = path.join(NPM_DIR, "yonk-node");
const loader = require(path.join(MAIN_DIR, "loader.js"));
const HOST_KEY = loader.platformKey();
const HOST_SUPPORTED = HOST_KEY ? false : `no prebuilt addon for ${process.platform}-${process.arch}`;

const EXPECTED = [
  "darwin-arm64",
  "darwin-x64",
  "linux-arm64-gnu",
  "linux-arm64-musl",
  "linux-x64-gnu",
  "linux-x64-musl",
  "win32-x64-msvc",
];

function tmpdir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "yonk-node-npm-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

// A JS stand-in for the addon: same exports, so the loader's lookup is tested without a build.
const FAKE_ADDON = 'module.exports = { merge: () => "fake merge", parseEntities: () => [], where: __filename };\n';

// Lays out node_modules/yonk-node (and the host's platform package) as npm would.
function install(root, { withPlatform = true, key = HOST_KEY } = {}) {
  const nm = path.join(root, "node_modules");
  const main = path.join(nm, "yonk-node");
  fs.mkdirSync(main, { recursive: true });
  for (const f of ["index.js", "loader.js", "package.json"]) fs.copyFileSync(path.join(MAIN_DIR, f), path.join(main, f));
  if (withPlatform) {
    const pkg = path.join(nm, "@yonk", `node-${key}`);
    fs.mkdirSync(pkg, { recursive: true });
    fs.writeFileSync(path.join(pkg, "addon.js"), FAKE_ADDON);
    fs.writeFileSync(path.join(pkg, "package.json"), JSON.stringify({ name: loader.packageName(key), main: "addon.js" }));
  }
  return main;
}

// Requires `yonk-node` from a fresh process rooted at `root`; prints the result or the error.
function requireIn(root, env = {}) {
  const e = { ...process.env, ...env };
  if (!("YONK_NODE_ADDON" in env)) delete e.YONK_NODE_ADDON;
  const script =
    'try { const y = require("yonk-node"); console.log(y.merge()); }' +
    " catch (err) { console.error(err.code + ': ' + err.message); process.exit(1); }";
  return spawnSync(process.execPath, ["-e", script], { cwd: root, encoding: "utf8", env: e });
}

test("loader, main package and stage script agree on the platform list", () => {
  const main = JSON.parse(fs.readFileSync(path.join(MAIN_DIR, "package.json"), "utf8"));
  assert.deepEqual(Object.keys(loader.PLATFORMS).sort(), EXPECTED);
  assert.deepEqual(Object.keys(PLATFORMS).sort(), EXPECTED);
  assert.deepEqual(Object.keys(main.optionalDependencies).sort(), EXPECTED.map((k) => `@yonk/node-${k}`));
  for (const v of Object.values(main.optionalDependencies)) assert.equal(v, main.version);
  assert.equal(main.name, "yonk-node");
  assert.equal(main.main, "index.js");
  assert.equal(main.types, "index.d.ts");
  for (const f of main.files) assert.ok(fs.existsSync(path.join(MAIN_DIR, f)), `files lists missing ${f}`);
  assert.equal(main.version, cargoVersion(), "npm version must match the workspace Cargo.toml");
});

test("platformKey maps os, arch and libc to a prebuilt package", () => {
  const cases = [
    [["linux", "x64", "gnu"], "linux-x64-gnu"],
    [["linux", "x64", "musl"], "linux-x64-musl"],
    [["linux", "arm64", "gnu"], "linux-arm64-gnu"],
    [["linux", "arm64", "musl"], "linux-arm64-musl"],
    [["darwin", "arm64"], "darwin-arm64"],
    [["darwin", "x64"], "darwin-x64"],
    [["win32", "x64"], "win32-x64-msvc"],
  ];
  for (const [args, want] of cases) assert.equal(loader.platformKey(...args), want, args.join("-"));
  for (const args of [["freebsd", "x64"], ["linux", "ia32", "gnu"], ["win32", "arm64"], ["linux", "riscv64", "musl"]]) {
    assert.equal(loader.platformKey(...args), undefined, args.join("-"));
  }
});

test("detectLibc reads the process report", () => {
  assert.equal(loader.detectLibc("linux", { header: { glibcVersionRuntime: "2.39" } }), "gnu");
  assert.equal(loader.detectLibc("linux", { header: {} }), "musl");
  assert.equal(loader.detectLibc("linux", JSON.stringify({ header: { glibcVersionRuntime: "2.17" } })), "gnu");
  assert.equal(loader.detectLibc("darwin"), undefined);
  assert.equal(loader.detectLibc("win32"), undefined);
});

test("load rejects an unsupported platform with a clear error", (t) => {
  const dir = tmpdir(t);
  for (const [platform, arch, libc, host] of [
    ["freebsd", "x64", undefined, "freebsd-x64"],
    ["linux", "ia32", "gnu", "linux-ia32-gnu"],
  ]) {
    assert.throws(
      () => loader.load({ platform, arch, libc, env: {}, dir }),
      (err) => {
        assert.equal(err.code, "YONK_NODE_NO_ADDON");
        assert.match(err.message, new RegExp(`no prebuilt addon for ${host}`));
        assert.match(err.message, /Supported: darwin-arm64/);
        assert.match(err.message, /build-node\.mjs/);
        return true;
      },
    );
  }
});

test("require('yonk-node') loads the installed platform package", { skip: HOST_SUPPORTED }, (t) => {
  const root = tmpdir(t);
  install(root);
  const r = requireIn(root);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), "fake merge");
});

test("require('yonk-node') explains a missing platform package", { skip: HOST_SUPPORTED }, (t) => {
  const root = tmpdir(t);
  install(root, { withPlatform: false });
  const r = requireIn(root);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /^YONK_NODE_NO_ADDON: /);
  assert.match(r.stderr, new RegExp(`@yonk/node-${HOST_KEY} is not installed`));
  assert.match(r.stderr, /--omit=optional/);
  assert.match(r.stderr, /build-node\.mjs/);
});

test("a package for another platform does not satisfy the loader", { skip: HOST_SUPPORTED }, (t) => {
  const root = tmpdir(t);
  const other = EXPECTED.find((k) => k !== HOST_KEY);
  install(root, { key: other });
  const r = requireIn(root);
  assert.equal(r.status, 1);
  assert.match(r.stderr, new RegExp(`@yonk/node-${HOST_KEY} is not installed`));
});

test("a locally built addon next to index.js wins over the package", { skip: HOST_SUPPORTED }, (t) => {
  const root = tmpdir(t);
  const main = install(root);
  // `.node` files go through process.dlopen, so stand in with a loader `req` that runs JS.
  const local = path.join(main, loader.addonFile(HOST_KEY));
  fs.writeFileSync(local, "");
  const seen = [];
  const req = (file) => {
    seen.push(file);
    return { merge: () => "local" };
  };
  req.resolve = () => assert.fail("must not look for the package");
  const addon = loader.load({ env: {}, dir: main, req });
  assert.equal(addon.merge(), "local");
  assert.deepEqual(seen, [local]);
});

test("YONK_NODE_ADDON overrides the lookup and must exist", (t) => {
  const root = tmpdir(t);
  install(root, { withPlatform: false, key: EXPECTED[0] });
  const custom = path.join(root, "custom", "addon.js");
  fs.mkdirSync(path.dirname(custom));
  fs.writeFileSync(custom, FAKE_ADDON.replace("fake merge", "custom merge"));
  const ok = requireIn(root, { YONK_NODE_ADDON: custom });
  assert.equal(ok.status, 0, ok.stderr);
  assert.equal(ok.stdout.trim(), "custom merge");

  const missing = requireIn(root, { YONK_NODE_ADDON: path.join(root, "nope.node") });
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /YONK_NODE_NO_ADDON: .*YONK_NODE_ADDON is set to .*no file exists there/);
  // The override even works on a platform with no prebuilt addon.
  assert.equal(loader.load({ platform: "freebsd", arch: "x64", env: { YONK_NODE_ADDON: custom } }).merge(), "custom merge");
});

test("an addon that fails to load is reported with its path", (t) => {
  const dir = tmpdir(t);
  const bad = path.join(dir, "broken.node");
  fs.writeFileSync(bad, "not a shared library");
  assert.throws(
    () => loader.load({ env: { YONK_NODE_ADDON: bad } }),
    (err) => err.code === "YONK_NODE_NO_ADDON" && err.message.includes(bad) && err.cause instanceof Error,
  );
});

test("nodePlatformKey maps keys and Rust triples", () => {
  const cases = [
    ["linux-x64-gnu", "linux-x64-gnu"],
    ["x86_64-unknown-linux-gnu", "linux-x64-gnu"],
    ["x86_64-unknown-linux-musl", "linux-x64-musl"],
    ["aarch64-unknown-linux-gnu", "linux-arm64-gnu"],
    ["aarch64-unknown-linux-musl", "linux-arm64-musl"],
    ["x86_64-apple-darwin", "darwin-x64"],
    ["aarch64-apple-darwin", "darwin-arm64"],
    ["x86_64-pc-windows-msvc", "win32-x64-msvc"],
  ];
  for (const [input, want] of cases) assert.equal(nodePlatformKey(input), want, input);
  for (const bad of ["linux-x64", "i686-unknown-linux-gnu", "x86_64-pc-windows-gnu", "nonsense"]) {
    assert.throws(() => nodePlatformKey(bad), /unknown target/, bad);
  }
});

test("stageNode writes napi platform packages and the main package", (t) => {
  const dir = tmpdir(t);
  const so = path.join(dir, "libyonk_node.so");
  const dll = path.join(dir, "yonk_node.dll");
  fs.writeFileSync(so, "so");
  fs.writeFileSync(dll, "dll");
  const out = path.join(dir, "dist");
  const written = stageNode({
    version: "1.2.3",
    outDir: out,
    addons: { "x86_64-unknown-linux-musl": so, "win32-x64-msvc": dll },
  });
  assert.deepEqual(written.map((d) => path.basename(d)), ["node-linux-x64-musl", "node-win32-x64-msvc", "yonk-node"]);

  const lp = JSON.parse(fs.readFileSync(path.join(out, "node-linux-x64-musl", "package.json"), "utf8"));
  assert.equal(lp.name, "@yonk/node-linux-x64-musl");
  assert.equal(lp.version, "1.2.3");
  assert.deepEqual([lp.os, lp.cpu, lp.libc], [["linux"], ["x64"], ["musl"]]);
  assert.equal(lp.main, "yonk.linux-x64-musl.node");
  assert.deepEqual(lp.files, ["yonk.linux-x64-musl.node", "LICENSE"]);
  assert.equal(fs.readFileSync(path.join(out, "node-linux-x64-musl", lp.main), "utf8"), "so");

  const wp = JSON.parse(fs.readFileSync(path.join(out, "node-win32-x64-msvc", "package.json"), "utf8"));
  assert.deepEqual([wp.os, wp.cpu, wp.libc, wp.main], [["win32"], ["x64"], undefined, "yonk.win32-x64-msvc.node"]);

  const mp = JSON.parse(fs.readFileSync(path.join(out, "yonk-node", "package.json"), "utf8"));
  assert.equal(mp.version, "1.2.3");
  assert.equal(Object.keys(mp.optionalDependencies).length, EXPECTED.length);
  for (const v of Object.values(mp.optionalDependencies)) assert.equal(v, "1.2.3");
  for (const f of mp.files) assert.ok(fs.existsSync(path.join(out, "yonk-node", f)), f);
});

test("stageNode puts the licence files into every package", (t) => {
  const dir = tmpdir(t);
  const addon = path.join(dir, "a.node");
  fs.writeFileSync(addon, "x");
  const third = path.join(dir, "third.txt");
  fs.writeFileSync(third, "their licences");
  const written = stageNode({
    version: "1.2.3",
    outDir: path.join(dir, "dist"),
    addons: { "linux-x64-gnu": addon },
    thirdParty: third,
  });
  for (const pkg of written) {
    const { files } = JSON.parse(fs.readFileSync(path.join(pkg, "package.json"), "utf8"));
    for (const f of ["LICENSE", "THIRD_PARTY_LICENSES.txt"]) {
      assert.ok(files.includes(f) && fs.statSync(path.join(pkg, f)).size > 0, `${pkg}: ${f}`);
    }
  }
});

test("staged packages load end to end", { skip: HOST_SUPPORTED }, (t) => {
  const dir = tmpdir(t);
  const fake = path.join(dir, "fake.node");
  fs.writeFileSync(fake, FAKE_ADDON);
  const out = path.join(dir, "dist");
  stageNode({ version: "0.0.1", outDir: out, addons: { [HOST_KEY]: fake } });
  const nm = path.join(dir, "app", "node_modules");
  fs.cpSync(path.join(out, "yonk-node"), path.join(nm, "yonk-node"), { recursive: true });
  fs.cpSync(path.join(out, `node-${HOST_KEY}`), path.join(nm, "@yonk", `node-${HOST_KEY}`), { recursive: true });
  // The staged main is a `.node` file; check the loader resolves exactly it.
  const seen = [];
  const req = Object.assign((f) => (seen.push(f), { merge: () => "ok" }), { resolve: require.resolve });
  assert.equal(loader.load({ env: {}, dir: path.join(nm, "yonk-node"), req }).merge(), "ok");
  assert.deepEqual(seen, [fs.realpathSync(path.join(nm, "@yonk", `node-${HOST_KEY}`, loader.addonFile(HOST_KEY)))]);
});

test("stageNode rejects bad input", (t) => {
  const dir = tmpdir(t);
  const addon = path.join(dir, "a.node");
  fs.writeFileSync(addon, "x");
  const out = path.join(dir, "dist");
  const s = (o) => () => stageNode({ version: "1.2.3", outDir: out, addons: { "linux-x64-gnu": addon }, ...o });
  assert.throws(s({ version: "1.2" }), /invalid version/);
  assert.throws(s({ addons: {} }), /no addons/);
  assert.throws(s({ addons: { "linux-x64-gnu": path.join(dir, "missing") } }), /addon not found/);
  assert.throws(s({ addons: { "linux-x64-gnu": addon, "x86_64-unknown-linux-gnu": addon } }), /two addons given for linux-x64-gnu/);
  assert.throws(s({ outDir: NPM_DIR }), /would overwrite the source/);
  assert.ok(fs.existsSync(path.join(MAIN_DIR, "package.json")), "source package must survive");
  assert.equal(fs.existsSync(path.join(NPM_DIR, "node-linux-x64-gnu")), false, "nothing written on error");
});

test("stage-node parseArgs and CLI", (t) => {
  const o = stageArgs(["--version", "2.0.0", "--out", "/tmp/x", "darwin-arm64=/b/a.node"]);
  assert.deepEqual([o.version, o.outDir, o.addons], ["2.0.0", path.resolve("/tmp/x"), { "darwin-arm64": path.resolve("/b/a.node") }]);
  assert.equal(stageArgs([]).version, cargoVersion());
  assert.throws(() => stageArgs(["--bogus"]), /unexpected argument/);

  const dir = tmpdir(t);
  const r = spawnSync(process.execPath, [path.join(NPM_DIR, "scripts", "stage-node.mjs"), "--out", dir, "linux-x64-gnu=/nope"], {
    encoding: "utf8",
  });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /stage-node: addon not found/);
});

test("build-node plans the cargo build and the copy", () => {
  assert.deepEqual(["linux", "darwin", "win32"].map(cdylibName), ["libyonk_node.so", "libyonk_node.dylib", "yonk_node.dll"]);

  const host = { platform: "linux", arch: "x64", libc: "gnu" };
  const dbg = plan({ env: {}, host });
  assert.equal(dbg.key, "linux-x64-gnu");
  assert.deepEqual(dbg.args, ["build", "-p", "yonk-node", "--features", "napi"]);
  assert.equal(dbg.artifact, path.join(REPO_DIR, "target", "debug", "libyonk_node.so"));
  assert.equal(dbg.dest, path.join(MAIN_DIR, "yonk.linux-x64-gnu.node"));

  const rel = plan({ release: true, target: "aarch64-apple-darwin", out: "/tmp/y.node", env: { CARGO_TARGET_DIR: "/ct" }, host });
  assert.equal(rel.key, "darwin-arm64");
  assert.deepEqual(rel.args.slice(5), ["--release", "--target", "aarch64-apple-darwin"]);
  assert.equal(rel.artifact, path.join(path.resolve("/ct"), "aarch64-apple-darwin", "release", "libyonk_node.dylib"));
  assert.equal(rel.dest, path.resolve("/tmp/y.node"));

  assert.throws(() => plan({ env: {}, host: { platform: "freebsd", arch: "x64" } }), /no yonk-node platform for freebsd-x64.*--target/);
  assert.throws(() => plan({ target: "mips-unknown-linux-gnu" }), /unknown target/);
  assert.deepEqual(buildArgs(["--release", "--dry-run", "--target", "x86_64-pc-windows-msvc"]), {
    release: true,
    dryRun: true,
    target: "x86_64-pc-windows-msvc",
    out: undefined,
  });
  assert.throws(() => buildArgs(["--target"]), /needs a value/);
});

test("build-node --dry-run runs nothing", { skip: HOST_SUPPORTED }, () => {
  const r = spawnSync(process.execPath, [path.join(NPM_DIR, "scripts", "build-node.mjs"), "--dry-run", "--out", "/tmp/never.node"], {
    encoding: "utf8",
    env: { ...process.env, PATH: "" },
  });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /^cargo build -p yonk-node --features napi\n/);
  assert.match(r.stdout, /-> .*never\.node/);
  assert.equal(fs.existsSync("/tmp/never.node"), false);
});

// Only when an addon is already built: the real thing, through the package.
function builtAddon() {
  if (process.env.YONK_NODE_ADDON) return process.env.YONK_NODE_ADDON;
  if (!HOST_KEY) return undefined;
  const targetDir = process.env.CARGO_TARGET_DIR ?? path.join(REPO_DIR, "target");
  const f = path.join(targetDir, "debug", cdylibName(process.platform));
  return fs.existsSync(f) ? f : undefined;
}
const BUILT = builtAddon();

test("a real built addon merges through staged packages", { skip: BUILT ? false : "no built addon" }, (t) => {
  const dir = tmpdir(t);
  const out = path.join(dir, "dist");
  stageNode({ version: "0.0.1", outDir: out, addons: { [HOST_KEY]: BUILT } });
  const nm = path.join(dir, "node_modules");
  fs.cpSync(path.join(out, "yonk-node"), path.join(nm, "yonk-node"), { recursive: true });
  fs.cpSync(path.join(out, `node-${HOST_KEY}`), path.join(nm, "@yonk", `node-${HOST_KEY}`), { recursive: true });
  const script = `
    const y = require("yonk-node");
    const base = "export function add(a, b) {\\n  return a + b;\\n}\\n";
    const r = y.merge({
      base,
      ours: base + "\\nexport function sub(a, b) {\\n  return a - b;\\n}\\n",
      theirs: base + "\\nexport function mul(a, b) {\\n  return a * b;\\n}\\n",
      path: "m.ts",
    });
    console.log(JSON.stringify({ clean: r.clean, strategy: r.report.strategy, names: y.parseEntities(r.text, "m.ts").map((e) => e.name).filter((n) => !n.includes("|")) }));`;
  const e = { ...process.env };
  delete e.YONK_NODE_ADDON;
  const r = spawnSync(process.execPath, ["-e", script], { cwd: dir, encoding: "utf8", env: e });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), { clean: true, strategy: "entity", names: ["add", "sub", "mul"] });
});
