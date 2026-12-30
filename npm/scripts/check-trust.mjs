#!/usr/bin/env node
// Asks npm, before anything is published, whether it trusts this GitHub
// Actions run to publish each staged package (npm trusted publishing: a
// short-lived identity instead of a stored token). npm itself hides why such a
// sign-in failed, and by then half the packages may be out.
//
//   node npm/scripts/check-trust.mjs [--warn] <staged package dir>...
//
// Exits 1 when npm refuses a package; with --warn (release candidates) it only
// prints a ::warning::. Needs `id-token: write`. No token is ever printed.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const REGISTRY = "https://registry.npmjs.org";

/** Returns [{ name, error }]; `error` is null when npm trusts this run. */
export async function checkTrust(names, { env = process.env, fetch = globalThis.fetch } = {}) {
  const { ACTIONS_ID_TOKEN_REQUEST_URL: url, ACTIONS_ID_TOKEN_REQUEST_TOKEN: bearer } = env;
  if (!url || !bearer) throw new Error("no GitHub identity: the job needs `id-token: write`");
  const idUrl = new URL(url);
  idUrl.searchParams.set("audience", "npm:registry.npmjs.org");
  const id = await request(fetch, idUrl.href, { headers: { authorization: `Bearer ${bearer}` } });
  if (!id.body?.value) throw new Error(`GitHub gave no identity token (${id.why})`);
  const results = [];
  for (const name of names) {
    const path = `/-/npm/v1/oidc/token/exchange/package/${name.replace("/", "%2f")}`;
    const res = await request(fetch, REGISTRY + path, {
      method: "POST",
      headers: { authorization: `Bearer ${id.body.value}` },
    });
    results.push({ name, error: res.body?.token ? null : res.why });
  }
  return results;
}

/** One request, retried on a network error or a 5xx. */
async function request(fetch, url, init) {
  let why;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const res = await fetch(url, { ...init, signal: AbortSignal.timeout(30_000) });
      const body = await res.json().catch(() => null);
      why = `HTTP ${res.status}${body?.message ? `: ${body.message}` : ""}`;
      if (res.status < 500) return { body: res.ok ? body : null, why };
    } catch (e) {
      why = e.message;
    }
  }
  return { body: null, why };
}

async function main(argv) {
  const warn = argv[0] === "--warn";
  const dirs = warn ? argv.slice(1) : argv;
  if (dirs.length === 0) throw new Error("no package directories given");
  const names = dirs.map((d) => JSON.parse(readFileSync(join(d, "package.json"), "utf8")).name);
  const level = warn ? "warning" : "error";
  let refused;
  try {
    refused = (await checkTrust(names)).filter((r) => r.error);
  } catch (e) {
    refused = [{ name: "every package", error: e.message }];
  }
  for (const { name, error } of refused) {
    console.log(`::${level}::npm does not trust this workflow to publish ${name} (${error}). See docs/RELEASING.md, section 1.`);
  }
  if (refused.length === 0) console.log(`npm trusts this workflow to publish ${names.join(", ")}.`);
  else if (!warn) process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main(process.argv.slice(2));
}
