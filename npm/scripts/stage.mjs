#!/usr/bin/env node
// Stage npm packages from built `yonk` binaries. Publishes nothing.
//
//   node npm/scripts/stage.mjs [--version X.Y.Z] [--out DIR] [--completions-from BIN] [--third-party FILE]
//     <target>=<binary> ...
//
// Every package gets the repository's LICENSE and, with --third-party (as in
// the release), that file as THIRD_PARTY_LICENSES.txt.
//
// <target> is an npm platform key (linux-x64, linux-arm64, darwin-x64,
// darwin-arm64, win32-x64, win32-arm64) or a Rust target triple (x86_64-unknown-linux-musl,
// aarch64-apple-darwin, ...). For each binary it writes
// DIR/<os>-<arch>/{package.json,README.md,bin/yonk[.exe]} as package
// @yonk/<os>-<arch> with matching `os` and `cpu` fields, and it writes
// DIR/yonk-cli, the main package, with its version and optionalDependencies set
// to the same version. The version defaults to the workspace Cargo.toml's.
// With --completions-from BIN (a yonk binary that runs on this machine), the
// main package also ships DIR/yonk-cli/completions/, the scripts
// `BIN completions <shell>` prints for bash, zsh, fish and PowerShell.
// The release workflow then runs `npm publish` in each directory, platform
// packages first.

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const NPM_DIR = path.resolve(HERE, "..");
const REPO_DIR = path.resolve(NPM_DIR, "..");
const SCOPE = "@yonk";

export const PLATFORMS = {
  "linux-x64": { os: "linux", cpu: "x64" },
  "linux-arm64": { os: "linux", cpu: "arm64" },
  "darwin-x64": { os: "darwin", cpu: "x64" },
  "darwin-arm64": { os: "darwin", cpu: "arm64" },
  "win32-x64": { os: "win32", cpu: "x64" },
  "win32-arm64": { os: "win32", cpu: "arm64" },
};

// Completion script file name per `yonk completions <shell>` shell, named as
// each shell's completion directory expects.
export const COMPLETIONS = {
  bash: "yonk.bash",
  zsh: "_yonk",
  fish: "yonk.fish",
  powershell: "yonk.ps1",
};

// `bin completions <shell>` for every shell in COMPLETIONS: file name -> script.
function completionScripts(bin) {
  const scripts = {};
  for (const [shell, file] of Object.entries(COMPLETIONS)) {
    const r = spawnSync(bin, ["completions", shell], { encoding: "utf8" });
    if (r.error) throw new Error(`running ${bin} completions ${shell}: ${r.error.message}`);
    if (r.status !== 0 || !r.stdout.trim()) {
      throw new Error(`${bin} completions ${shell} failed (exit ${r.status}): ${r.stderr.trim()}`);
    }
    scripts[file] = r.stdout;
  }
  return scripts;
}

const TRIPLE_ARCH = { x86_64: "x64", aarch64: "arm64" };

// Maps an npm platform key or a Rust target triple to an npm platform key.
export function platformKey(target) {
  if (PLATFORMS[target]) return target;
  const [arch, ...rest] = target.split("-");
  const cpu = TRIPLE_ARCH[arch];
  const os = rest.includes("linux")
    ? "linux"
    : rest.includes("darwin")
      ? "darwin"
      : rest.includes("windows")
        ? "win32"
        : undefined;
  const key = cpu && os ? `${os}-${cpu}` : undefined;
  if (!key || !PLATFORMS[key]) {
    throw new Error(`unknown target "${target}"; expected one of ${Object.keys(PLATFORMS).join(", ")} or a Rust triple for them`);
  }
  return key;
}

export function cargoVersion(cargoToml = path.join(REPO_DIR, "Cargo.toml")) {
  const text = fs.readFileSync(cargoToml, "utf8");
  const section = text.split(/^\[workspace\.package\]\s*$/m)[1] ?? text.split(/^\[package\]\s*$/m)[1] ?? "";
  const m = section.split(/^\[/m)[0].match(/^version\s*=\s*"([^"]+)"/m);
  if (!m) throw new Error(`no version found in ${cargoToml}`);
  return m[1];
}

const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function writeJson(file, value) {
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n");
}

// The licence files every package ships: name in the package -> source.
export function licenceFiles(thirdParty) {
  const files = { LICENSE: path.join(REPO_DIR, "LICENSE") };
  if (thirdParty !== undefined) files["THIRD_PARTY_LICENSES.txt"] = thirdParty;
  for (const src of Object.values(files)) {
    if (!fs.statSync(src, { throwIfNoEntry: false })?.isFile()) throw new Error(`licence file not found: ${src}`);
  }
  return files;
}

export function copyLicences(files, dir) {
  for (const [name, src] of Object.entries(files)) fs.copyFileSync(src, path.join(dir, name));
  return Object.keys(files);
}

// Stages every package. `binaries` maps a target (key or triple) to a binary path.
// Returns the directories written, platform packages first.
export function stage({ version, outDir, binaries, completionsFrom, thirdParty, mainDir = path.join(NPM_DIR, "yonk-cli") }) {
  if (!SEMVER.test(version)) throw new Error(`invalid version "${version}"`);
  const entries = Object.entries(binaries);
  if (entries.length === 0) throw new Error("no binaries given");

  const byKey = new Map();
  for (const [target, bin] of entries) {
    const key = platformKey(target);
    if (byKey.has(key)) throw new Error(`two binaries given for ${key}`);
    if (!fs.statSync(bin, { throwIfNoEntry: false })?.isFile()) throw new Error(`binary not found: ${bin}`);
    byKey.set(key, bin);
  }
  const licences = licenceFiles(thirdParty);
  let completions;
  if (completionsFrom !== undefined) {
    if (!fs.statSync(completionsFrom, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`completions binary not found: ${completionsFrom}`);
    }
    // Before anything is written, so a failing binary leaves no half stage.
    completions = completionScripts(completionsFrom);
  }

  const main = JSON.parse(fs.readFileSync(path.join(mainDir, "package.json"), "utf8"));
  for (const key of byKey.keys()) {
    if (!(`${SCOPE}/${key}` in (main.optionalDependencies ?? {}))) {
      throw new Error(`${SCOPE}/${key} is missing from optionalDependencies in ${mainDir}/package.json`);
    }
  }
  const mainOut = path.join(outDir, "yonk-cli");
  if (path.resolve(mainOut) === path.resolve(mainDir) || path.resolve(outDir) === path.resolve(mainDir)) {
    throw new Error(`--out ${outDir} would overwrite the source package ${mainDir}`);
  }
  const written = [];
  fs.mkdirSync(outDir, { recursive: true });

  for (const [key, bin] of byKey) {
    const { os, cpu } = PLATFORMS[key];
    const dir = path.join(outDir, key);
    fs.rmSync(dir, { recursive: true, force: true });
    fs.mkdirSync(path.join(dir, "bin"), { recursive: true });
    const exe = os === "win32" ? "yonk.exe" : "yonk";
    const dest = path.join(dir, "bin", exe);
    fs.copyFileSync(bin, dest);
    fs.chmodSync(dest, 0o755);
    writeJson(path.join(dir, "package.json"), {
      name: `${SCOPE}/${key}`,
      version,
      description: `The ${os} ${cpu} binary for yonk-cli.`,
      license: main.license,
      repository: { ...main.repository, directory: undefined },
      homepage: main.homepage,
      os: [os],
      cpu: [cpu],
      files: [`bin/${exe}`, ...copyLicences(licences, dir)],
      preferUnplugged: true,
    });
    fs.writeFileSync(
      path.join(dir, "README.md"),
      `# ${SCOPE}/${key}\n\nThe ${os} ${cpu} binary of \`yonk\`. Install [yonk-cli](https://www.npmjs.com/package/yonk-cli) instead; it picks this package for you.\n`,
    );
    written.push(dir);
  }

  fs.rmSync(mainOut, { recursive: true, force: true });
  fs.mkdirSync(path.join(mainOut, "bin"), { recursive: true });
  fs.copyFileSync(path.join(mainDir, "bin", "yonk.js"), path.join(mainOut, "bin", "yonk.js"));
  fs.chmodSync(path.join(mainOut, "bin", "yonk.js"), 0o755);
  fs.copyFileSync(path.join(mainDir, "README.md"), path.join(mainOut, "README.md"));
  let files = [...(main.files ?? []), ...copyLicences(licences, mainOut)];
  if (completions) {
    fs.mkdirSync(path.join(mainOut, "completions"));
    for (const [file, text] of Object.entries(completions)) {
      fs.writeFileSync(path.join(mainOut, "completions", file), text);
    }
    files = [...files, ...Object.keys(completions).map((f) => `completions/${f}`)];
  }
  const optionalDependencies = {};
  for (const name of Object.keys(main.optionalDependencies ?? {})) optionalDependencies[name] = version;
  writeJson(path.join(mainOut, "package.json"), { ...main, version, files, optionalDependencies });
  written.push(mainOut);
  return written;
}

export function parseArgs(argv) {
  const opts = { version: undefined, outDir: path.join(NPM_DIR, "dist"), binaries: {}, completionsFrom: undefined, thirdParty: undefined };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--version" || a === "--out" || a === "--completions-from" || a === "--third-party") {
      const v = argv[++i];
      if (v === undefined) throw new Error(`${a} needs a value`);
      if (a === "--version") opts.version = v;
      else if (a === "--out") opts.outDir = path.resolve(v);
      else if (a === "--third-party") opts.thirdParty = path.resolve(v);
      else opts.completionsFrom = path.resolve(v);
    } else if (a.includes("=") && !a.startsWith("-")) {
      const at = a.indexOf("=");
      opts.binaries[a.slice(0, at)] = path.resolve(a.slice(at + 1));
    } else {
      throw new Error(`unexpected argument "${a}"`);
    }
  }
  opts.version ??= cargoVersion();
  return opts;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    for (const dir of stage(parseArgs(process.argv.slice(2)))) console.log(dir);
  } catch (err) {
    console.error(`stage: ${err.message}`);
    console.error("usage: node npm/scripts/stage.mjs [--version X.Y.Z] [--out DIR] [--completions-from BIN] [--third-party FILE] <target>=<binary> ...");
    process.exit(1);
  }
}
