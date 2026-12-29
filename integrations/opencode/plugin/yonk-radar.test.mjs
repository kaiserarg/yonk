// Tests for the OpenCode radar plugin (bead yonk-dff.21), with a stubbed
// `yonk` (YONK_BIN points at a shell script) in a temp git repository.
// Run: node --test integrations/opencode/plugin/yonk-radar.test.mjs
// (Node 22.18+ or 23.6+, which run the .ts plugin without a build step.)

import { test, before, after, beforeEach } from 'node:test';
import * as assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import * as path from 'node:path';
import { YonkRadar } from './yonk-radar.ts';

const unix = process.platform !== 'win32';
let root, repo, outside, callsFile;

const CLASH = {
  target: 'src/a.ts',
  clear: false,
  hits: [
    {
      source: 'worktree',
      branch: 'agent/beta',
      worktree: '../beta',
      agent: 'agent-beta',
      path: 'src/a.ts',
      entity: 'foo',
      kind: 'function',
      change: 'modified',
      uncommitted: true,
      theirs: 'export function foo() {\n  return 42;\n}\n',
    },
  ],
  warnings: [],
};
const CLEAR = { target: 'src/a.ts', clear: true, hits: [], warnings: [] };

/** Writes a fake `yonk` that logs its args and prints `report` with `code`. */
function stub(name, report, code) {
  const file = path.join(root, `${name}.sh`);
  const json = path.join(root, `${name}.json`);
  writeFileSync(json, typeof report === 'string' ? report : JSON.stringify(report));
  writeFileSync(
    file,
    `#!/bin/sh\necho "$PWD|$*" >> '${callsFile}'\ncat '${json}'\nexit ${code}\n`,
  );
  chmodSync(file, 0o755);
  return file;
}

function calls() {
  return existsSync(callsFile) ? readFileSync(callsFile, 'utf8').trim().split('\n').filter(Boolean) : [];
}

function client() {
  const logs = [];
  return { logs, app: { log: async (opts) => { logs.push(opts.body); return true; } } };
}

async function hooks(c = client()) {
  return { c, h: await YonkRadar({ directory: repo, worktree: repo, client: c }) };
}

before(() => {
  root = mkdtempSync(path.join(tmpdir(), 'yonk-opencode-'));
  repo = path.join(root, 'repo');
  outside = path.join(root, 'outside');
  callsFile = path.join(root, 'calls.log');
  mkdirSync(path.join(repo, 'src'), { recursive: true });
  mkdirSync(outside);
  writeFileSync(path.join(repo, 'src/a.ts'), 'export function foo() {\n  return 1;\n}\n');
  execFileSync('git', ['init', '-q'], { cwd: repo });
});

after(() => rmSync(root, { recursive: true, force: true }));

beforeEach(() => {
  rmSync(callsFile, { force: true });
  delete process.env.YONK_RADAR_HOOK;
  delete process.env.YONK_BIN;
});

test('a clash rejects the edit with radar\'s message', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const { h } = await hooks();
  await assert.rejects(
    h['tool.execute.before']({ tool: 'edit', sessionID: 's1' }, { args: { filePath: 'src/a.ts' } }),
    (err) => {
      assert.match(err.message, /^yonk radar: src\/a\.ts is changed elsewhere; coordinate before editing\./);
      assert.match(err.message, /modified function foo on agent\/beta \(\.\.\/beta\) by agent-beta, uncommitted/);
      assert.match(err.message, /\| {3}return 42;/);
      assert.match(err.message, /agent-beta is editing function foo right now \(uncommitted\)/);
      return true;
    },
  );
  // Ran from the repository root with the repo-relative path.
  const [call] = calls();
  assert.ok(call.endsWith('|radar --json src/a.ts'), call);
});

test('no clash lets the edit through', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clear', CLEAR, 0);
  const { h, c } = await hooks();
  await h['tool.execute.before']({ tool: 'write', sessionID: 's1' }, { args: { filePath: path.join(repo, 'src/new.ts') } });
  assert.deepEqual(calls().map((l) => l.split('|')[1]), ['radar --json src/new.ts']);
  assert.deepEqual(c.logs, []);
});

test('a missing yonk binary lets the edit through with a warning', async () => {
  process.env.YONK_BIN = path.join(root, 'no-such-yonk');
  const { h, c } = await hooks();
  await h['tool.execute.before']({ tool: 'edit', sessionID: 's1' }, { args: { filePath: 'src/a.ts' } });
  assert.equal(c.logs.length, 1);
  assert.equal(c.logs[0].level, 'warn');
  assert.equal(c.logs[0].service, 'yonk-radar');
  assert.match(c.logs[0].message, /not found; install Yonk/);
});

test('radar errors and bad output never block', { skip: !unix }, async () => {
  for (const [name, report, code, warn] of [
    ['fail', 'fatal: boom', 1, /yonk radar failed \(exit 1\)/],
    ['garbage', 'not json', 2, /printed no JSON report/],
  ]) {
    process.env.YONK_BIN = stub(name, report, code);
    const { h, c } = await hooks();
    await h['tool.execute.before']({ tool: 'edit' }, { args: { filePath: 'src/a.ts' } });
    assert.match(c.logs[0].message, warn);
  }
});

test('a missing client falls back to console.warn', async (t) => {
  process.env.YONK_BIN = path.join(root, 'no-such-yonk');
  const warn = t.mock.method(console, 'warn', () => {});
  const h = await YonkRadar({ directory: repo });
  await h['tool.execute.before']({ tool: 'edit' }, { args: { filePath: 'src/a.ts' } });
  assert.equal(warn.mock.callCount(), 1);
  assert.match(warn.mock.calls[0].arguments[0], /yonk-radar: .*not found/);
});

test('blocks once per finding, then lets the retry through; `always` keeps blocking', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const call = (h, s = 's1') => h['tool.execute.before']({ tool: 'edit', sessionID: s }, { args: { filePath: 'src/a.ts' } });
  const { h } = await hooks();
  await assert.rejects(call(h));
  await call(h);
  await assert.rejects(call(h, 's2'), 'another session sees the finding once too');

  process.env.YONK_RADAR_HOOK = 'always';
  const { h: h2 } = await hooks();
  await assert.rejects(call(h2));
  await assert.rejects(call(h2));
});

test('`off`, non-edit tools and files outside a repository skip radar', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const { h } = await hooks();
  await h['tool.execute.before']({ tool: 'read' }, { args: { filePath: 'src/a.ts' } });
  await h['tool.execute.before']({ tool: 'bash' }, { args: { command: 'echo hi > src/a.ts' } });
  await h['tool.execute.before']({ tool: 'edit' }, { args: {} });
  await h['tool.execute.before']({ tool: 'edit' }, undefined);
  await h['tool.execute.before']({ tool: 'write' }, { args: { filePath: path.join(outside, 'x.ts') } });
  process.env.YONK_RADAR_HOOK = 'off';
  await h['tool.execute.before']({ tool: 'edit' }, { args: { filePath: 'src/a.ts' } });
  assert.deepEqual(calls(), []);
});

test('apply_patch checks every file the patch names', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const patchText = [
    '*** Begin Patch',
    '*** Update File: src/a.ts',
    '@@',
    '-*** Update File: src/content-not-a-header.ts',
    '+  return 2;',
    '*** Add File: src/b.ts',
    '+export const b = 1;',
    '*** End Patch',
  ].join('\n');
  const { h } = await hooks();
  await assert.rejects(
    h['tool.execute.before']({ tool: 'apply_patch' }, { args: { patchText } }),
    /yonk radar: src\/a\.ts is changed elsewhere[\s\S]*yonk radar: src\/b\.ts is changed elsewhere/,
  );
  assert.deepEqual(calls().map((l) => l.split('|')[1]), ['radar --json src/a.ts', 'radar --json src/b.ts']);
});

test('the module exports only the plugin (OpenCode loads every export)', async () => {
  const mod = await import('./yonk-radar.ts');
  assert.deepEqual(Object.keys(mod), ['YonkRadar']);
});

// End to end with the real binary: set YONK_TEST_BIN to a built `yonk`
// (crates/yonk/tests/opencode_plugin.rs does). `alpha` commits a change to
// foo in a worktree; the plugin, editing from `main`, must block once.
const realBin = process.env.YONK_TEST_BIN;
test('real yonk radar: a change in another worktree blocks the edit', { skip: !realBin && 'YONK_TEST_BIN not set' }, async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'yonk-opencode-e2e-'));
  try {
    const main = path.join(dir, 'main');
    mkdirSync(path.join(main, 'src'), { recursive: true });
    const env = {
      ...process.env,
      GIT_AUTHOR_NAME: 'T', GIT_AUTHOR_EMAIL: 't@example.com',
      GIT_COMMITTER_NAME: 'T', GIT_COMMITTER_EMAIL: 't@example.com',
      GIT_CEILING_DIRECTORIES: dir,
    };
    delete env.GIT_DIR;
    delete env.GIT_WORK_TREE;
    const git = (cwd, ...args) => execFileSync('git', args, { cwd, env });
    const base = 'export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n';
    git(main, 'init', '-q', '-b', 'main');
    writeFileSync(path.join(main, 'src/a.ts'), base);
    git(main, 'add', '-A');
    git(main, 'commit', '-q', '-m', 'base');
    const alpha = path.join(dir, 'alpha');
    git(main, 'worktree', 'add', '-q', '-b', 'agent/alpha', alpha);
    writeFileSync(path.join(alpha, 'src/a.ts'), base.replace('return 1', 'return 10'));
    git(alpha, 'commit', '-q', '-am', 'alpha changes foo');

    process.env.YONK_BIN = realBin;
    const c = client();
    const h = await YonkRadar({ directory: main, worktree: main, client: c });
    const edit = (filePath) => h['tool.execute.before']({ tool: 'edit', sessionID: 'e2e' }, { args: { filePath } });
    await assert.rejects(edit('src/a.ts'), (err) => {
      assert.match(err.message, /src\/a\.ts is changed elsewhere/);
      assert.match(err.message, /modified function foo on agent\/alpha/);
      assert.match(err.message, /return 10;/);
      return true;
    });
    await edit('src/a.ts'); // the retry goes through
    await edit('src/untouched.ts'); // a file nobody changed
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
