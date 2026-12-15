// Finds and loads the yonk-node native addon (a napi-rs `.node` file).
//
// npm installs exactly one of the optional @yonk-cli/node-<platform>
// packages: the one whose `os`, `cpu` and `libc` fields match this machine.
// The loader tries, in order:
//
//   1. YONK_NODE_ADDON, a path to an addon of your own (e.g. built with
//      `node npm/scripts/build-node.mjs` in a Yonk checkout);
//   2. yonk.<platform>.node next to this file (what build-node.mjs writes);
//   3. the @yonk-cli/node-<platform> package.
//
// When none matches it throws an Error with code YONK_NODE_NO_ADDON whose
// message says what was tried and how to fix it, never a bare
// MODULE_NOT_FOUND.
"use strict";

const fs = require("fs");
const path = require("path");

const SCOPE = "@yonk-cli";

// Platform key -> npm `os`, `cpu` and (Linux only) `libc` fields, and the
// Rust target the addon is built for.
const PLATFORMS = {
  "darwin-arm64": { os: "darwin", cpu: "arm64", target: "aarch64-apple-darwin" },
  "darwin-x64": { os: "darwin", cpu: "x64", target: "x86_64-apple-darwin" },
  "linux-arm64-gnu": { os: "linux", cpu: "arm64", libc: "glibc", target: "aarch64-unknown-linux-gnu" },
  "linux-arm64-musl": { os: "linux", cpu: "arm64", libc: "musl", target: "aarch64-unknown-linux-musl" },
  "linux-x64-gnu": { os: "linux", cpu: "x64", libc: "glibc", target: "x86_64-unknown-linux-gnu" },
  "linux-x64-musl": { os: "linux", cpu: "x64", libc: "musl", target: "x86_64-unknown-linux-musl" },
  "win32-x64-msvc": { os: "win32", cpu: "x64", target: "x86_64-pc-windows-msvc" },
};

// "gnu" or "musl" on Linux, undefined elsewhere. `report` is injectable for tests.
function detectLibc(platform = process.platform, report) {
  if (platform !== "linux") return undefined;
  try {
    const r = report ?? (process.report && process.report.getReport());
    const header = typeof r === "string" ? JSON.parse(r).header : r && r.header;
    if (header) return header.glibcVersionRuntime ? "gnu" : "musl";
  } catch {
    // Fall through to the filesystem probe.
  }
  try {
    if (fs.readdirSync("/lib").some((f) => f.startsWith("ld-musl-"))) return "musl";
  } catch {
    // No /lib: assume glibc.
  }
  return "gnu";
}

// The platform key for this machine, or undefined when no prebuilt addon exists.
function platformKey(platform = process.platform, arch = process.arch, libc = detectLibc(platform)) {
  let key = `${platform}-${arch}`;
  if (platform === "linux") key += `-${libc ?? "gnu"}`;
  else if (platform === "win32") key += "-msvc";
  return PLATFORMS[key] ? key : undefined;
}

function addonFile(key) {
  return `yonk.${key}.node`;
}

function packageName(key) {
  return `${SCOPE}/node-${key}`;
}

function noAddon(message, cause) {
  const err = new Error(message, cause ? { cause } : undefined);
  err.code = "YONK_NODE_NO_ADDON";
  return err;
}

const FROM_SOURCE =
  "Build it from a Yonk checkout with `node npm/scripts/build-node.mjs` " +
  "(needs Rust), then set YONK_NODE_ADDON to the .node file it prints.";

function requireAddon(file, what, req) {
  try {
    return req(file);
  } catch (cause) {
    throw noAddon(`yonk-node: could not load ${what} (${file}): ${cause.message}`, cause);
  }
}

// Loads the addon. Every argument is injectable for tests.
function load({
  platform = process.platform,
  arch = process.arch,
  libc,
  env = process.env,
  dir = __dirname,
  req = require,
} = {}) {
  if (env.YONK_NODE_ADDON) {
    const file = path.resolve(env.YONK_NODE_ADDON);
    if (!fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
      throw noAddon(`yonk-node: YONK_NODE_ADDON is set to ${env.YONK_NODE_ADDON}, but no file exists there.`);
    }
    return requireAddon(file, "YONK_NODE_ADDON", req);
  }
  const resolvedLibc = libc ?? detectLibc(platform);
  const key = platformKey(platform, arch, resolvedLibc);
  if (!key) {
    const host = platform === "linux" ? `${platform}-${arch}-${resolvedLibc}` : `${platform}-${arch}`;
    throw noAddon(
      `yonk-node has no prebuilt addon for ${host}. ` +
        `Supported: ${Object.keys(PLATFORMS).join(", ")}. ${FROM_SOURCE}`,
    );
  }
  const local = path.join(dir, addonFile(key));
  if (fs.existsSync(local)) return requireAddon(local, "the locally built addon", req);

  const pkg = packageName(key);
  let resolved;
  try {
    resolved = req.resolve(pkg, { paths: [dir] });
  } catch {
    throw noAddon(
      `yonk-node: the package ${pkg} is not installed, so the native addon for ${key} is missing. ` +
        "Reinstall without --no-optional / --omit=optional (for example `npm i yonk-node`). " +
        FROM_SOURCE,
    );
  }
  return requireAddon(resolved, pkg, req);
}

module.exports = { PLATFORMS, SCOPE, detectLibc, platformKey, addonFile, packageName, load };
