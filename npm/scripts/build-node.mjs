#!/usr/bin/env node
// Build the yonk-node addon locally and put it where the loader finds it.
//
//   node npm/scripts/build-node.mjs [--release] [--target TRIPLE] [--out FILE] [--dry-run]
//
// Runs `cargo build -p yonk-node --features napi` (offline-capable: it only
// needs the crates already in Cargo.lock), then copies the cdylib to
// npm/yonk-node/yonk.<platform>.node, which `require("yonk-node")` loads
// before any prebuilt package. Prints the path of the .node file. Without
// --target it builds for this machine; --target needs that Rust target
// installed. --dry-run prints the cargo command and the copy, and runs nothing.

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import { nodePlatformKey } from "./stage-node.mjs";

const require = createRequire(import.meta.url);
const HERE = path.dirname(fileURLToPath(import.meta.url));
const NPM_DIR = path.resolve(HERE, "..");
const REPO_DIR = path.resolve(NPM_DIR, "..");
const MAIN_DIR = path.join(NPM_DIR, "yonk-node");
const loader = require(path.join(MAIN_DIR, "loader.js"));

// The file cargo writes for the yonk-node cdylib on an OS.
export function cdylibName(os) {
  if (os === "win32") return "yonk_node.dll";
  if (os === "darwin") return "libyonk_node.dylib";
  return "libyonk_node.so";
}

// Resolves the options into the cargo command, the artifact and the destination.
export function plan({ release = false, target, out, env = process.env, host = {} } = {}) {
  const key = target
    ? nodePlatformKey(target)
    : loader.platformKey(host.platform ?? process.platform, host.arch ?? process.arch, host.libc);
  if (!key) {
    throw new Error(
      `no yonk-node platform for ${host.platform ?? process.platform}-${host.arch ?? process.arch}; ` +
        `pass --target one of ${Object.values(loader.PLATFORMS).map((p) => p.target).join(", ")}`,
    );
  }
  const profile = release ? "release" : "debug";
  const args = ["build", "-p", "yonk-node", "--features", "napi"];
  if (release) args.push("--release");
  if (target) args.push("--target", target);
  const targetDir = env.CARGO_TARGET_DIR ? path.resolve(env.CARGO_TARGET_DIR) : path.join(REPO_DIR, "target");
  const artifact = path.join(targetDir, ...(target ? [target] : []), profile, cdylibName(loader.PLATFORMS[key].os));
  const dest = out ? path.resolve(out) : path.join(MAIN_DIR, loader.addonFile(key));
  return { key, args, artifact, dest };
}

export function parseArgs(argv) {
  const opts = { release: false, target: undefined, out: undefined, dryRun: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--release") opts.release = true;
    else if (a === "--dry-run") opts.dryRun = true;
    else if (a === "--target" || a === "--out") {
      const v = argv[++i];
      if (v === undefined) throw new Error(`${a} needs a value`);
      opts[a.slice(2)] = v;
    } else throw new Error(`unexpected argument "${a}"`);
  }
  return opts;
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  const p = plan(opts);
  if (opts.dryRun) {
    console.log(`cargo ${p.args.join(" ")}`);
    console.log(`copy ${p.artifact} -> ${p.dest}`);
    return;
  }
  const r = spawnSync("cargo", p.args, { cwd: REPO_DIR, stdio: ["ignore", "inherit", "inherit"] });
  if (r.error) throw new Error(`could not run cargo: ${r.error.message}`);
  if (r.status !== 0) throw new Error(`cargo ${p.args.join(" ")} failed`);
  if (!fs.existsSync(p.artifact)) throw new Error(`cargo succeeded but ${p.artifact} is missing`);
  fs.mkdirSync(path.dirname(p.dest), { recursive: true });
  fs.copyFileSync(p.artifact, p.dest);
  console.log(p.dest);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (err) {
    console.error(`build-node: ${err.message}`);
    console.error("usage: node npm/scripts/build-node.mjs [--release] [--target TRIPLE] [--out FILE] [--dry-run]");
    process.exit(1);
  }
}
