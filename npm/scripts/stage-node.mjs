#!/usr/bin/env node
// Stage the yonk-node npm packages from built napi addons. Publishes nothing.
//
//   node npm/scripts/stage-node.mjs [--version X.Y.Z] [--out DIR] [--third-party FILE] <target>=<addon> ...
//
// Every package gets the repository's LICENSE and, with --third-party (as in
// the release), that file as THIRD_PARTY_LICENSES.txt.
//
// <target> is a yonk-node platform key (linux-x64-gnu, linux-x64-musl,
// linux-arm64-gnu, linux-arm64-musl, darwin-x64, darwin-arm64,
// win32-x64-msvc) or the Rust target triple it is built for
// (x86_64-unknown-linux-gnu, aarch64-apple-darwin, ...). <addon> is the
// cdylib cargo built (libyonk_node.so, libyonk_node.dylib, yonk_node.dll) or
// a .node copy of it. For each addon it writes
// DIR/node-<key>/{package.json,README.md,yonk.<key>.node} as package
// @yonk/node-<key>, with `os`, `cpu` and (Linux) `libc` fields so npm
// installs only the matching one. It also writes DIR/yonk-node, the main
// package, with its version and optionalDependencies set to the same version.
// The version defaults to the workspace Cargo.toml's. A release job then runs
// `npm publish` in each directory, platform packages first.

import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import { cargoVersion, copyLicences, licenceFiles } from "./stage.mjs";

const require = createRequire(import.meta.url);
const HERE = path.dirname(fileURLToPath(import.meta.url));
const NPM_DIR = path.resolve(HERE, "..");
const MAIN_DIR = path.join(NPM_DIR, "yonk-node");
const loader = require(path.join(MAIN_DIR, "loader.js"));

export const PLATFORMS = loader.PLATFORMS;

const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

// Maps a platform key or a Rust target triple to a yonk-node platform key.
export function nodePlatformKey(target) {
  if (PLATFORMS[target]) return target;
  const key = Object.keys(PLATFORMS).find((k) => PLATFORMS[k].target === target);
  if (!key) {
    throw new Error(
      `unknown target "${target}"; expected one of ${Object.keys(PLATFORMS).join(", ")} or their Rust triples`,
    );
  }
  return key;
}

function writeJson(file, value) {
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n");
}

// Stages every package. `addons` maps a target (key or triple) to an addon path.
// Returns the directories written, platform packages first.
export function stageNode({ version, outDir, addons, thirdParty, mainDir = MAIN_DIR }) {
  if (!SEMVER.test(version)) throw new Error(`invalid version "${version}"`);
  const entries = Object.entries(addons);
  if (entries.length === 0) throw new Error("no addons given");

  const byKey = new Map();
  for (const [target, file] of entries) {
    const key = nodePlatformKey(target);
    if (byKey.has(key)) throw new Error(`two addons given for ${key}`);
    if (!fs.statSync(file, { throwIfNoEntry: false })?.isFile()) throw new Error(`addon not found: ${file}`);
    byKey.set(key, file);
  }

  const main = JSON.parse(fs.readFileSync(path.join(mainDir, "package.json"), "utf8"));
  for (const key of byKey.keys()) {
    if (!(loader.packageName(key) in (main.optionalDependencies ?? {}))) {
      throw new Error(`${loader.packageName(key)} is missing from optionalDependencies in ${mainDir}/package.json`);
    }
  }
  const mainOut = path.join(outDir, "yonk-node");
  const src = path.resolve(mainDir);
  if (path.resolve(mainOut) === src || path.resolve(outDir) === src) {
    throw new Error(`--out ${outDir} would overwrite the source package ${mainDir}`);
  }
  const licences = licenceFiles(thirdParty);
  const written = [];
  fs.mkdirSync(outDir, { recursive: true });

  for (const [key, file] of byKey) {
    const { os, cpu, libc } = PLATFORMS[key];
    const dir = path.join(outDir, `node-${key}`);
    const name = loader.packageName(key);
    const addon = loader.addonFile(key);
    fs.rmSync(dir, { recursive: true, force: true });
    fs.mkdirSync(dir, { recursive: true });
    fs.copyFileSync(file, path.join(dir, addon));
    const pkg = {
      name,
      version,
      description: `The ${key} native addon for yonk-node.`,
      license: main.license,
      repository: { ...main.repository, directory: undefined },
      homepage: main.homepage,
      os: [os],
      cpu: [cpu],
      main: addon,
      files: [addon, ...copyLicences(licences, dir)],
    };
    if (libc) pkg.libc = [libc];
    writeJson(path.join(dir, "package.json"), pkg);
    fs.writeFileSync(
      path.join(dir, "README.md"),
      `# ${name}\n\nThe ${key} native addon of \`yonk-node\`. Install [yonk-node](https://www.npmjs.com/package/yonk-node) instead; it picks this package for you.\n`,
    );
    written.push(dir);
  }

  fs.rmSync(mainOut, { recursive: true, force: true });
  fs.mkdirSync(mainOut, { recursive: true });
  for (const f of main.files) fs.copyFileSync(path.join(mainDir, f), path.join(mainOut, f));
  const optionalDependencies = {};
  for (const name of Object.keys(main.optionalDependencies ?? {})) optionalDependencies[name] = version;
  const files = [...main.files, ...copyLicences(licences, mainOut)];
  writeJson(path.join(mainOut, "package.json"), { ...main, version, files, optionalDependencies });
  written.push(mainOut);
  return written;
}

export function parseArgs(argv) {
  const opts = { version: undefined, outDir: path.join(NPM_DIR, "dist"), addons: {}, thirdParty: undefined };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--version" || a === "--out" || a === "--third-party") {
      const v = argv[++i];
      if (v === undefined) throw new Error(`${a} needs a value`);
      if (a === "--version") opts.version = v;
      else if (a === "--out") opts.outDir = path.resolve(v);
      else opts.thirdParty = path.resolve(v);
    } else if (a.includes("=") && !a.startsWith("-")) {
      const at = a.indexOf("=");
      opts.addons[a.slice(0, at)] = path.resolve(a.slice(at + 1));
    } else {
      throw new Error(`unexpected argument "${a}"`);
    }
  }
  opts.version ??= cargoVersion();
  return opts;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    for (const dir of stageNode(parseArgs(process.argv.slice(2)))) console.log(dir);
  } catch (err) {
    console.error(`stage-node: ${err.message}`);
    console.error("usage: node npm/scripts/stage-node.mjs [--version X.Y.Z] [--out DIR] [--third-party FILE] <target>=<addon> ...");
    process.exit(1);
  }
}
