#!/usr/bin/env node
// Thin launcher for the `yonk` native binary.
//
// npm installs exactly one of the optional @yonk-cli/<os>-<arch> packages (the
// one whose `os` and `cpu` fields match this machine). This shim finds that
// package's binary and runs it with the same arguments, stdio and exit code.
// Set YONK_BINARY to an absolute path to use a binary of your own instead.
"use strict";

const { spawnSync } = require("child_process");
const fs = require("fs");
const path = require("path");

const PLATFORMS = {
  "darwin-arm64": "@yonk-cli/darwin-arm64",
  "darwin-x64": "@yonk-cli/darwin-x64",
  "linux-arm64": "@yonk-cli/linux-arm64",
  "linux-x64": "@yonk-cli/linux-x64",
  "win32-x64": "@yonk-cli/win32-x64",
  "win32-arm64": "@yonk-cli/win32-arm64",
};

function binaryName(platform) {
  return platform === "win32" ? "yonk.exe" : "yonk";
}

// Returns the binary path, or throws an Error with a message for the user.
function findBinary(platform = process.platform, arch = process.arch, env = process.env) {
  if (env.YONK_BINARY) {
    // Resolve to an absolute path so a bare name never falls back to a PATH
    // lookup (which could find this shim again).
    const bin = path.resolve(env.YONK_BINARY);
    if (!fs.statSync(bin, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`YONK_BINARY is set to ${env.YONK_BINARY}, but no file exists there.`);
    }
    return bin;
  }
  const key = `${platform}-${arch}`;
  const pkg = PLATFORMS[key];
  if (!pkg) {
    throw new Error(
      `yonk-cli has no prebuilt binary for ${key}. ` +
        `Supported: ${Object.keys(PLATFORMS).join(", ")}. ` +
        "Install from source with `cargo install yonk`, or set YONK_BINARY.",
    );
  }
  // Platform packages have no `exports` field, so this subpath resolves.
  const rel = `${pkg}/bin/${binaryName(platform)}`;
  try {
    return require.resolve(rel);
  } catch {
    throw new Error(
      `The package ${pkg} is not installed, so the yonk binary for ${key} is missing. ` +
        "Reinstall without --no-optional / --omit=optional (for example `npm i -g yonk-cli`), " +
        "or install from source with `cargo install yonk`.",
    );
  }
}

function main() {
  let bin;
  try {
    bin = findBinary();
  } catch (err) {
    process.stderr.write(`yonk: ${err.message}\n`);
    return 1;
  }
  const res = spawnSync(bin, process.argv.slice(2), { stdio: "inherit", windowsHide: true });
  if (res.error) {
    process.stderr.write(`yonk: could not run ${bin}: ${res.error.message}\n`);
    return 1;
  }
  if (res.signal) {
    // Re-raise the signal so the parent sees the same termination.
    process.kill(process.pid, res.signal);
    return 1;
  }
  return res.status ?? 1;
}

if (require.main === module) {
  process.exitCode = main();
}

module.exports = { PLATFORMS, binaryName, findBinary };
