#!/usr/bin/env node
// Check that the npm names Yonk publishes are free (or ours) before the first
// publish. Read-only; run by a human, never by verify.sh.
//
//   node npm/scripts/check-names.mjs [--registry URL] [--owner USER]
//
// Exit 0 only if every name is available or ours, every scope exists, and no
// name is blocked by npm's similar-name rule. A failed request is `unknown`,
// never `available`.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const NPM_DIR = path.resolve(HERE, "..");
const DEFAULT_REGISTRY = "https://registry.npmjs.org";

export function packageNames(npmDir = NPM_DIR) {
  const names = new Set();
  for (const dir of ["yonk-cli", "yonk-node"]) {
    const pkg = JSON.parse(fs.readFileSync(path.join(npmDir, dir, "package.json"), "utf8"));
    names.add(pkg.name);
    for (const dep of Object.keys(pkg.optionalDependencies || {})) names.add(dep);
  }
  return [...names].sort();
}

export function encodeName(name) {
  return name.startsWith("@") ? name.replace("/", "%2f") : name;
}

export function classify(status, body, owner) {
  if (status === 404) return "available";
  if (status === 200) {
    const maint = Array.isArray(body?.maintainers) ? body.maintainers : [];
    return owner && maint.some((m) => m && m.name === owner) ? "ours" : "taken";
  }
  return "unknown";
}

async function get(url) {
  try {
    const res = await fetch(url, { headers: { accept: "application/json" } });
    let body = null;
    if (res.status === 200) {
      try {
        body = await res.json();
      } catch {
        body = null;
      }
    } else {
      await res.arrayBuffer().catch(() => {});
    }
    return { status: res.status, body };
  } catch {
    return { status: 0, body: null };
  }
}

export async function checkNames({ registry = DEFAULT_REGISTRY, owner, npmDir = NPM_DIR } = {}) {
  const base = registry.replace(/\/+$/, "");
  const names = packageNames(npmDir);
  const lines = [];
  let ok = true;

  const scopes = [...new Set(names.filter((n) => n.startsWith("@")).map((n) => n.split("/")[0]))];
  for (const at of scopes) {
    const scope = at.slice(1);
    const { status } = await get(`${base}/-/org/${scope}/package`);
    if (status === 200) {
      lines.push(`scope ${at}: exists`);
    } else {
      ok = false;
      lines.push(
        `scope ${at}: missing (status ${status || "error"}): create the npm org "${scope}" (npmjs.com/org/create) before the first publish`,
      );
    }
  }

  for (const name of names) {
    const { status, body } = await get(`${base}/${encodeName(name)}`);
    const verdict = classify(status, body, owner);
    let line = `${name}: ${verdict}`;
    if (verdict === "unknown") line += ` (status ${status || "error"})`;
    if (verdict !== "available" && verdict !== "ours") ok = false;
    if (!name.startsWith("@")) {
      const stripped = name.replace(/[-_.]/g, "");
      if (stripped !== name) {
        const sim = await get(`${base}/${stripped}`);
        if (sim.status === 200) {
          ok = false;
          line += `; blocked: similar name "${stripped}" exists`;
        } else if (sim.status !== 404) {
          ok = false;
          line += `; similar name "${stripped}" unknown (status ${sim.status || "error"})`;
        }
      }
    }
    lines.push(line);
  }
  return { ok, lines };
}

const USAGE = "usage: check-names.mjs [--registry URL] [--owner USER]";

export function parseArgs(argv) {
  const opts = { registry: DEFAULT_REGISTRY, owner: undefined };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if ((a === "--registry" || a === "--owner") && i + 1 < argv.length) {
      opts[a.slice(2)] = argv[++i];
    } else {
      return { error: `bad argument "${a}"\n${USAGE}` };
    }
  }
  return opts;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.error) {
    console.error(opts.error);
    process.exit(2);
  }
  const { ok, lines } = await checkNames(opts);
  console.log(lines.join("\n"));
  process.exit(ok ? 0 : 1);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
