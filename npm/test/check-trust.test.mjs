// npm/scripts/check-trust.mjs against stand-ins for GitHub and npm.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { checkTrust } from "../scripts/check-trust.mjs";

const script = fileURLToPath(new URL("../scripts/check-trust.mjs", import.meta.url));
const env = {
  ACTIONS_ID_TOKEN_REQUEST_URL: "https://github.test/id?v=1",
  ACTIONS_ID_TOKEN_REQUEST_TOKEN: "bearer",
};
const reply = (status, body) => new Response(JSON.stringify(body), { status });

test("asks npm about each package with the run's identity", async () => {
  const calls = [];
  const fetch = async (url, init) => {
    calls.push([init.method ?? "GET", url, init.headers.authorization]);
    if (url.startsWith("https://github.test/")) return reply(200, { value: "id" });
    return url.endsWith("yonk-cli") ? reply(201, { token: "t" }) : reply(404, { message: "no trust" });
  };
  assert.deepEqual(await checkTrust(["yonk-cli", "@yonk/linux-x64"], { env, fetch }), [
    { name: "yonk-cli", error: null },
    { name: "@yonk/linux-x64", error: "HTTP 404: no trust" },
  ]);
  const npm = "https://registry.npmjs.org/-/npm/v1/oidc/token/exchange/package/";
  assert.deepEqual(calls, [
    ["GET", "https://github.test/id?v=1&audience=npm%3Aregistry.npmjs.org", "Bearer bearer"],
    ["POST", `${npm}yonk-cli`, "Bearer id"],
    ["POST", `${npm}@yonk%2flinux-x64`, "Bearer id"],
  ]);
});

test("retries a server error, and reports one that stays", async () => {
  let n = 0;
  const flaky = (bad) => async (url) => {
    if (url.startsWith("https://github.test/")) return reply(200, { value: "id" });
    return n++ < bad ? reply(503, {}) : reply(200, { token: "t" });
  };
  assert.equal((await checkTrust(["yonk-cli"], { env, fetch: flaky(1) }))[0].error, null);
  n = 0;
  assert.equal((await checkTrust(["yonk-cli"], { env, fetch: flaky(9) }))[0].error, "HTTP 503");
});

test("no identity fails a release and only warns in a dry run", () => {
  const dir = mkdtempSync(join(tmpdir(), "yonk-trust-"));
  try {
    mkdirSync(join(dir, "p"));
    writeFileSync(join(dir, "p", "package.json"), '{"name":"yonk-cli"}');
    const clean = { ...process.env };
    delete clean.ACTIONS_ID_TOKEN_REQUEST_URL;
    delete clean.ACTIONS_ID_TOKEN_REQUEST_TOKEN;
    const run = (...a) => spawnSync(process.execPath, [script, ...a], { env: clean, encoding: "utf8" });
    const real = run(join(dir, "p"));
    assert.equal(real.status, 1, real.stderr);
    assert.match(real.stdout, /^::error::.*id-token: write/);
    const dry = run("--warn", join(dir, "p"));
    assert.equal(dry.status, 0, dry.stderr);
    assert.match(dry.stdout, /^::warning::/);
    assert.notEqual(run().status, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
