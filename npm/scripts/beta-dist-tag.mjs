#!/usr/bin/env node
// Picks the npm dist-tag for a pre-release that is published (a beta, never a
// release candidate): `latest` as long as the package has no stable `latest`,
// because that is what `npm install <package>` gives people, else `next`.
//
//   node npm/scripts/beta-dist-tag.mjs <package>
//
// Asks the registry once, prints `dist_tag=<tag>` for $GITHUB_OUTPUT, and says
// why on stderr. Exits 1 without an answer when the registry can't be read.
import { spawnSync } from "node:child_process";

const VERSION = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/;

/** The version `latest` points at, or null when the package has none. */
function latestOf(name) {
  const res = spawnSync("npm", ["view", name, "dist-tags", "--json"], { encoding: "utf8", timeout: 300_000 });
  if (res.error) throw res.error;
  let body;
  try {
    body = JSON.parse(res.stdout);
  } catch {
    throw new Error(`exit ${res.status}, no JSON: ${res.stderr.trim() || "no message"}`);
  }
  if (res.status !== 0) {
    if (body?.error?.code === "E404") return null;
    throw new Error(body?.error?.summary || `exit ${res.status}`);
  }
  if (body === null || typeof body !== "object" || Array.isArray(body) || body.error) {
    throw new Error(`unexpected answer: ${res.stdout.trim()}`);
  }
  return body.latest ?? null;
}

function pick(name) {
  const latest = latestOf(name);
  if (latest === null) return { tag: "latest", why: "has no `latest` yet" };
  const parts = VERSION.exec(latest);
  if (!parts) throw new Error(`\`latest\` is not a version: ${JSON.stringify(latest)}`);
  return parts[1]
    ? { tag: "latest", why: `has no stable version yet (\`latest\` is ${latest})` }
    : { tag: "next", why: `has a stable \`latest\`, ${latest}` };
}

const name = process.argv[2];
try {
  if (!name) throw new Error("no package name given");
  const { tag, why } = pick(name);
  console.error(`${name} ${why}: publishing this pre-release as \`${tag}\`.`);
  console.log(`dist_tag=${tag}`);
} catch (e) {
  const message = e.message.replace(/\s*\n\s*/g, " ");
  console.error(`::error::can't read npm's dist-tags of ${name}, so nothing is published (${message}).`);
  process.exitCode = 1;
}
