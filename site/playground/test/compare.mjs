// The playground merges exactly like the CLI.
//
//   bash site/playground/build.sh
//   cargo build -p yonk
//   node site/playground/test/compare.mjs --yonk target/debug/yonk [--chrome google-chrome]
//
// Every case in tests/fixtures/ (merge and diff3 styles), every example in the
// playground's menu and a few edge cases are merged twice: by `yonk merge`
// and by the real page in headless Chrome (over the DevTools protocol). The
// merged text and clean/conflict status must match byte for byte. It also
// checks that a share link (inputs in the URL fragment) reproduces the merge
// in the page's own result pane. Needs Node 22+ (global WebSocket); no npm
// packages and no network.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const site = path.resolve(here, "..");
const root = path.resolve(site, "../..");

function arg(name, fallback) {
  const i = process.argv.indexOf(name);
  return i > 0 ? process.argv[i + 1] : fallback;
}
const yonk = path.resolve(arg("--yonk", path.join(root, "target/debug/yonk")));
const chrome = arg("--chrome", process.env.CHROME || "google-chrome");

if (!fs.existsSync(path.join(site, "pkg/yonk_wasm_bg.wasm"))) {
  console.error("compare.mjs: site/playground/pkg is missing; run site/playground/build.sh first");
  process.exit(2);
}

// ---- cases -----------------------------------------------------------------

function fixtureCases() {
  const dir = path.join(root, "tests/fixtures");
  const cases = [];
  const isDir = (d) => fs.statSync(d).isDirectory();
  const baseOf = (d) => fs.readdirSync(d).find((f) => f.startsWith("base."));
  const add = (name, d) => {
    const ext = baseOf(d).slice(5);
    const read = (s) => fs.readFileSync(path.join(d, `${s}.${ext}`), "utf8");
    const c = { path: `${path.basename(name)}.${ext}`, base: read("base"), ours: read("ours"), theirs: read("theirs") };
    cases.push({ name, style: "merge", ...c });
    if (fs.existsSync(path.join(d, "expect_conflict"))) cases.push({ name: `${name} (diff3)`, style: "diff3", ...c });
  };
  // Like crates/yonk-wasm/src/tests.rs: a fixture holds base.<ext>, or is a
  // group of such fixtures one level down; verify_* are whole projects.
  for (const name of fs.readdirSync(dir).sort()) {
    const d = path.join(dir, name);
    if (!isDir(d) || name.startsWith("verify_")) continue;
    if (baseOf(d)) {
      add(name, d);
      continue;
    }
    for (const sub of fs.readdirSync(d).sort()) {
      const s = path.join(d, sub);
      if (isDir(s) && baseOf(s)) add(`${name}/${sub}`, s);
    }
  }
  return cases;
}

const { EXAMPLES } = await import(path.join(site, "examples.js"));
const cases = [
  ...fixtureCases(),
  ...EXAMPLES.map((e) => ({ name: `example ${e.id}`, style: "merge", path: e.path, base: e.base, ours: e.ours, theirs: e.theirs })),
  { name: "unsupported language", style: "merge", path: "notes.txt", base: "a\nb\nc\n", ours: "A\nb\nc\n", theirs: "a\nb\nC\n" },
  { name: "line conflict zdiff3", style: "zdiff3", path: "notes.md", base: "a\n", ours: "b\n", theirs: "c\n" },
  { name: "unparsable python", style: "merge", path: "x.py", base: "def (:\n", ours: "def (:\nx\n", theirs: "y\ndef (:\n" },
  { name: "unicode", style: "merge", path: "u.ts", base: "const ä = 'ü';\n", ours: "const ä = 'ü';\nconst ß = '→';\n", theirs: "const ä = 'ü';\nconst 名前 = 1;\n" },
];

// ---- the CLI ---------------------------------------------------------------

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "yonk-playground-"));
function cli(c) {
  const file = (n, text) => {
    const p = path.join(tmp, n);
    fs.writeFileSync(p, text);
    return p;
  };
  const out = path.join(tmp, "out");
  const r = spawnSync(
    yonk,
    ["merge", "--output", out, "--conflict-style", c.style,
      file("base", c.base), file("ours", c.ours), file("theirs", c.theirs), c.path],
    { cwd: tmp, env: { ...process.env, YONK_STATS: "0" }, encoding: "utf8" },
  );
  if (r.status !== 0 && r.status !== 1) throw new Error(`yonk merge failed on ${c.name}: ${r.status} ${r.stderr}`);
  return { merged: fs.readFileSync(out, "utf8"), clean: r.status === 0 };
}

// ---- a static server and headless Chrome -----------------------------------

const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm" };
const server = http.createServer((req, res) => {
  const rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "") || "index.html";
  const p = path.resolve(site, rel);
  if (!p.startsWith(site + path.sep) || !fs.existsSync(p) || !fs.statSync(p).isFile()) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "content-type": types[path.extname(p)] || "application/octet-stream" });
  fs.createReadStream(p).pipe(res);
});
await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
const pageUrl = `http://127.0.0.1:${server.address().port}/index.html`;

const profile = fs.mkdtempSync(path.join(os.tmpdir(), "yonk-chrome-"));
const browser = spawn(chrome, [
  "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run", "--disable-extensions",
  "--no-proxy-server", "--disable-background-networking", "--disable-component-update",
  "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });
browser.on("error", (e) => fail(`cannot start ${chrome}: ${e.message}`));

const wsUrl = await new Promise((ok, no) => {
  let err = "";
  const t = setTimeout(() => no(new Error("Chrome did not start: " + err)), 30000);
  browser.stderr.on("data", (d) => {
    err += d;
    const m = /DevTools listening on (ws:\/\/\S+)/.exec(err);
    if (m) { clearTimeout(t); ok(m[1]); }
  });
});
const port = new URL(wsUrl).port;
const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
let nextId = 0;
const waiting = new Map();
const consoleErrors = [];
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && waiting.has(msg.id)) {
    waiting.get(msg.id)(msg);
    waiting.delete(msg.id);
  } else if (msg.method === "Runtime.exceptionThrown") {
    consoleErrors.push(msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
  }
};
function send(method, params = {}) {
  const id = ++nextId;
  ws.send(JSON.stringify({ id, method, params }));
  return new Promise((ok) => waiting.set(id, ok));
}
async function evaluate(expression) {
  const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.error || r.result.exceptionDetails) {
    throw new Error(`in page: ${JSON.stringify(r.error || r.result.exceptionDetails)}`);
  }
  return r.result.result.value;
}
async function load(url) {
  await send("Page.navigate", { url });
  for (let i = 0; i < 300; i++) {
    const ok = await evaluate(
      "window.yonkPlayground ? window.yonkPlayground.ready.then(() => document.getElementById('status').dataset.conflicts !== undefined) : false",
    ).catch(() => false);
    if (ok) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`page did not become ready: ${url} ${consoleErrors.join("\n")}`);
}

let failures = 0;
function check(name, ok, detail) {
  if (!ok) {
    failures++;
    console.error(`FAIL ${name}${detail ? `\n${detail}` : ""}`);
  }
}
function fail(msg) {
  console.error(`compare.mjs: ${msg}`);
  cleanup();
  process.exit(1);
}
function cleanup() {
  try { ws.close(); } catch {}
  browser.kill();
  server.close();
  fs.rmSync(tmp, { recursive: true, force: true });
}

try {
  await send("Runtime.enable");
  await send("Page.enable");
  await load(pageUrl);

  // 1. Every case, merged by the page's own wasm module.
  const inputs = cases.map(({ path: p, style, base, ours, theirs }) => ({ path: p, style, base, ours, theirs }));
  const results = await evaluate(`(${JSON.stringify(inputs)}).map((c) => window.yonkPlayground.merge(c))`);
  cases.forEach((c, i) => {
    const want = cli(c);
    const got = results[i];
    check(`${c.name}: merged text`, got.merged === want.merged, `--- cli\n${want.merged}--- playground\n${got.merged}`);
    check(`${c.name}: clean/conflict`, (got.conflicts === 0) === want.clean, `cli clean=${want.clean}, playground conflicts=${got.conflicts}`);
  });

  // The Git side of the page merges as a file of no known kind, by lines. It
  // must leave the conflicts the engine reports for git's own merge.
  const gits = await evaluate(`(${JSON.stringify(inputs)}).map((c) => window.yonkPlayground.gitMerge(c).conflicts)`);
  cases.forEach((c, i) => check(`${c.name}: git's side`, gits[i] === results[i].git_conflicts, `shown ${gits[i]}, reported ${results[i].git_conflicts}`));

  // 2. The page shows the first example on load, as the CLI merges it.
  const first = cases.find((c) => c.name === `example ${EXAMPLES[0].id}`);
  const shown = await evaluate("document.getElementById('merged').textContent");
  check("first example on load", shown === cli(first).merged, shown);

  // 3. Share links: a fragment reproduces the inputs and the merge.
  for (const c of [cases.find((x) => x.name.startsWith("example py_broken")), cases.find((x) => x.style === "diff3"), cases.at(-1)]) {
    const frag = await evaluate(`window.yonkPlayground.encodeState(${JSON.stringify(c)})`);
    check(`${c.name}: share fragment`, /^(z1|j1)\.[A-Za-z0-9_-]+$/.test(frag), frag);
    await send("Page.navigate", { url: "about:blank" });
    await load(`${pageUrl}#${frag}`);
    const ui = await evaluate(`({
      merged: document.getElementById('merged').textContent,
      conflicts: Number(document.getElementById('status').dataset.conflicts),
      inputs: ['path', 'style', 'base', 'ours', 'theirs'].map((f) => document.getElementById(f).value),
      findings: document.getElementById('findings').textContent,
    })`);
    const want = cli(c);
    check(`${c.name}: share link inputs`, JSON.stringify(ui.inputs) === JSON.stringify([c.path, c.style, c.base, c.ours, c.theirs]));
    check(`${c.name}: share link merge`, ui.merged === want.merged && (ui.conflicts === 0) === want.clean, ui.merged);
    if (c.name.startsWith("example py_broken")) {
      check("broken reference is reported", ui.findings.includes("broken-reference"), ui.findings);
    }
  }
  check("no page errors", consoleErrors.length === 0, consoleErrors.join("\n"));
} catch (e) {
  fail(e.stack || String(e));
}
cleanup();
if (failures) {
  console.error(`compare.mjs: ${failures} check(s) failed`);
  process.exit(1);
}
console.log(`compare.mjs: ${cases.length} cases merge identically in the playground and the CLI; share links OK`);
