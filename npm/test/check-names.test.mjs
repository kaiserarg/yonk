import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import net from "node:net";
import { spawnSync, spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

import { packageNames, encodeName, classify, checkNames, parseArgs } from "../scripts/check-names.mjs";

const NPM = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SCRIPT = path.join(NPM, "scripts", "check-names.mjs");
const SCOPE_ROUTE = "/-/org/yonk-cli/package";

// routes: path -> [status, body]; anything else 404.
async function withRegistry(routes, fn) {
  const server = http.createServer((req, res) => {
    const [status, body] = routes[req.url] || [404, {}];
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(body));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  try {
    return await fn(`http://127.0.0.1:${server.address().port}`);
  } finally {
    await new Promise((r) => server.close(r));
  }
}

function runCli(args) {
  return new Promise((resolve) => {
    const p = spawn(process.execPath, [SCRIPT, ...args]);
    let out = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", (d) => (out += d));
    p.on("close", (code) => resolve({ code, out }));
  });
}

const read = (d) => JSON.parse(fs.readFileSync(path.join(NPM, d, "package.json"), "utf8"));

test("packageNames covers both packages and every optional dependency", () => {
  const cli = read("yonk-cli");
  const node = read("yonk-node");
  const names = packageNames();
  const expected = 2 + Object.keys(cli.optionalDependencies || {}).length + Object.keys(node.optionalDependencies).length;
  assert.equal(names.length, expected);
  assert.ok(names.includes("yonk-node") && names.includes("yonk-cli"));
  assert.ok(names.some((n) => n.startsWith("@yonk-cli/node-")));
  assert.deepEqual(names, [...names].sort());
});

test("encodeName", () => {
  assert.equal(encodeName("@yonk-cli/node-darwin-x64"), "@yonk-cli%2fnode-darwin-x64");
  assert.equal(encodeName("yonk-node"), "yonk-node");
});

test("classify table", () => {
  const rows = [
    [404, null, undefined, "available"],
    [200, { maintainers: [{ name: "me" }] }, "me", "ours"],
    [200, { maintainers: [{ name: "x" }] }, "me", "taken"],
    [200, { maintainers: [{ name: "me" }] }, undefined, "taken"],
    [500, null, "me", "unknown"],
    [0, null, "me", "unknown"],
    [403, null, "me", "unknown"],
  ];
  for (const [s, b, o, want] of rows) assert.equal(classify(s, b, o), want, `${s}`);
});

test("parseArgs", () => {
  assert.equal(parseArgs(["--bogus"]).error !== undefined, true);
  assert.equal(parseArgs(["--owner"]).error !== undefined, true);
  assert.equal(parseArgs(["--owner", "me", "--registry", "http://x"]).owner, "me");
});

test("all free and scope exists: ok", async () => {
  await withRegistry({ [SCOPE_ROUTE]: [200, []] }, async (registry) => {
    const r = await checkNames({ registry });
    assert.equal(r.ok, true, r.lines.join("\n"));
    assert.ok(r.lines.some((l) => l.startsWith("yonk-node: available")));
  });
});

test("ours vs taken", async () => {
  const routes = (name) => ({
    [SCOPE_ROUTE]: [200, []],
    "/yonk-node": [200, { maintainers: [{ name }] }],
  });
  await withRegistry(routes("me"), async (registry) => {
    const r = await checkNames({ registry, owner: "me" });
    assert.ok(r.lines.includes("yonk-node: ours"));
    assert.equal(r.ok, true);
  });
  await withRegistry(routes("someone"), async (registry) => {
    const r = await checkNames({ registry, owner: "me" });
    assert.ok(r.lines.includes("yonk-node: taken"));
    assert.equal(r.ok, false);
  });
});

test("5xx is unknown, never available", async () => {
  await withRegistry({ [SCOPE_ROUTE]: [200, []], "/yonk-node": [500, {}] }, async (registry) => {
    const r = await checkNames({ registry });
    assert.ok(r.lines.some((l) => l.startsWith("yonk-node: unknown")));
    assert.equal(r.ok, false);
  });
});

test("refused connection is unknown, no crash", async () => {
  const srv = net.createServer();
  await new Promise((r) => srv.listen(0, "127.0.0.1", r));
  const port = srv.address().port;
  await new Promise((r) => srv.close(r));
  const r = await runCli(["--registry", `http://127.0.0.1:${port}`]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /yonk-node: unknown/);
});

test("missing scope fails with the org hint", async () => {
  await withRegistry({}, async (registry) => {
    const r = await runCli(["--registry", registry + "/"]);
    assert.equal(r.code, 1);
    assert.match(r.out, /create the npm org "yonk-cli"/);
  });
});

test("similar stripped name blocks", async () => {
  await withRegistry({ [SCOPE_ROUTE]: [200, []], "/yonknode": [200, {}] }, async (registry) => {
    const r = await checkNames({ registry });
    assert.ok(r.lines.some((l) => l.startsWith("yonk-node: available") && l.includes("blocked")));
    assert.equal(r.ok, false);
  });
});

test("bad flag exits 2", () => {
  const r = spawnSync(process.execPath, [SCRIPT, "--nope"]);
  assert.equal(r.status, 2);
});
