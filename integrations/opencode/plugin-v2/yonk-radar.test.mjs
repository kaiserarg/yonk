// Tests for the OpenCode 2 radar plugin (bead yonk-6942), with a stubbed
// `yonk` (YONK_BIN points at a shell script) in a temp git repository and a
// fake OpenCode 2 plugin context that records `ctx.tool.hook` registrations.
// Run: node --test integrations/opencode/plugin-v2/yonk-radar.test.mjs
// (Node 22.18+ or 23.6+, which run the .ts plugin without a build step.)

import { test, before, after, beforeEach } from 'node:test';
import * as assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { createServer } from 'node:http';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import * as path from 'node:path';
import { fileURLToPath } from 'node:url';
import plugin from './yonk-radar.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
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

/** A fake OpenCode 2 context: `tool.hook` is a method that records callbacks. */
function fakeCtx(directory = repo) {
  return {
    location: { directory, workspaceID: 'w1', project: { id: 'p1', directory, canonical: directory } },
    tool: {
      registered: [],
      async hook(name, cb) {
        this.registered.push({ name, cb });
        return { dispose: async () => {} };
      },
    },
  };
}

/** Runs setup and returns a function that fires `execute.before` like OpenCode does. */
async function setup(ctx = fakeCtx()) {
  const cleanup = await plugin.setup(ctx);
  assert.equal(cleanup, undefined, 'setup returns no cleanup');
  const hooks = ctx.tool.registered.filter((r) => r.name === 'execute.before');
  assert.equal(hooks.length, 1);
  return (tool, input, sessionID = 's1') =>
    hooks[0].cb({ tool, input, sessionID, agent: 'build', messageID: 'm1', id: 'c1', codemode: false });
}

before(() => {
  root = mkdtempSync(path.join(tmpdir(), 'yonk-opencode-v2-'));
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

test('the module is a V2 plugin: only a default export with id and setup', async () => {
  const mod = await import('./yonk-radar.ts');
  assert.deepEqual(Object.keys(mod), ['default']);
  assert.equal(mod.default.id, 'yonk-radar');
  assert.equal(typeof mod.default.setup, 'function');
  // The shape `Plugin.define` from @opencode/plugin accepts and returns as is.
  assert.deepEqual(Object.keys(mod.default).sort(), ['id', 'setup']);
});

test('setup registers one execute.before tool hook and nothing else', async () => {
  const ctx = fakeCtx();
  await plugin.setup(ctx);
  assert.deepEqual(ctx.tool.registered.map((r) => r.name), ['execute.before']);
});

test('a clash rejects the edit with radar\'s message', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const fire = await setup();
  await assert.rejects(fire('edit', { path: 'src/a.ts', oldString: 'return 1', newString: 'return 2' }), (err) => {
    assert.match(err.message, /^yonk radar: src\/a\.ts is changed elsewhere; coordinate before editing\./);
    assert.match(err.message, /modified function foo on agent\/beta \(\.\.\/beta\) by agent-beta, uncommitted/);
    assert.match(err.message, /\| {3}return 42;/);
    assert.match(err.message, /agent-beta is editing function foo right now \(uncommitted\)/);
    return true;
  });
  // Ran from the repository root with the repo-relative path.
  const [call] = calls();
  assert.ok(call.endsWith('|radar --json src/a.ts'), call);
});

test('relative paths resolve against ctx.location.directory', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clear', CLEAR, 0);
  const fire = await setup(fakeCtx(path.join(repo, 'src')));
  await fire('write', { path: 'a.ts', content: 'x' });
  assert.deepEqual(calls().map((l) => l.split('|')[1]), ['radar --json src/a.ts']);
});

test('no clash lets the edit through', { skip: !unix }, async (t) => {
  process.env.YONK_BIN = stub('clear', CLEAR, 0);
  const warn = t.mock.method(console, 'warn', () => {});
  const fire = await setup();
  await fire('write', { path: path.join(repo, 'src/new.ts'), content: 'export {};\n' });
  assert.deepEqual(calls().map((l) => l.split('|')[1]), ['radar --json src/new.ts']);
  assert.equal(warn.mock.callCount(), 0);
});

test('a missing yonk binary lets the edit through with a warning on stderr', async (t) => {
  process.env.YONK_BIN = path.join(root, 'no-such-yonk');
  const warn = t.mock.method(console, 'warn', () => {});
  const fire = await setup();
  await fire('edit', { path: 'src/a.ts' });
  assert.equal(warn.mock.callCount(), 1);
  assert.match(warn.mock.calls[0].arguments[0], /^yonk-radar: .*not found; install Yonk/);
});

test('radar errors and bad output never block', { skip: !unix }, async (t) => {
  const warn = t.mock.method(console, 'warn', () => {});
  for (const [name, report, code, expected] of [
    ['fail', 'fatal: boom', 1, /yonk radar failed \(exit 1\)/],
    ['garbage', 'not json', 2, /printed no JSON report/],
  ]) {
    process.env.YONK_BIN = stub(name, report, code);
    warn.mock.resetCalls();
    const fire = await setup();
    await fire('edit', { path: 'src/a.ts' });
    assert.match(warn.mock.calls[0].arguments[0], expected);
  }
});

test('blocks once per finding, then lets the retry through; `always` keeps blocking', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const fire = await setup();
  const edit = (s) => fire('edit', { path: 'src/a.ts' }, s);
  await assert.rejects(edit('s1'));
  await edit('s1');
  await assert.rejects(edit('s2'), 'another session sees the finding once too');

  process.env.YONK_RADAR_HOOK = 'always';
  const fire2 = await setup();
  await assert.rejects(fire2('edit', { path: 'src/a.ts' }));
  await assert.rejects(fire2('edit', { path: 'src/a.ts' }));
});

test('`off`, non-edit tools, bad input and files outside a repository skip radar', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clash', CLASH, 2);
  const fire = await setup();
  await fire('read', { path: 'src/a.ts' });
  await fire('read', { filePath: 'src/a.ts' });
  await fire('shell', { command: 'echo hi > src/a.ts' });
  await fire('edit', {});
  await fire('edit', undefined);
  await fire('edit', 'src/a.ts');
  await fire(undefined, { path: 'src/a.ts' });
  await fire('write', { path: path.join(outside, 'x.ts'), content: '' });
  process.env.YONK_RADAR_HOOK = 'off';
  await fire('edit', { path: 'src/a.ts' });
  assert.deepEqual(calls(), []);
});

test('patch checks every file the patch names', { skip: !unix }, async () => {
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
  const fire = await setup();
  await assert.rejects(
    fire('patch', { patchText }),
    /yonk radar: src\/a\.ts is changed elsewhere[\s\S]*yonk radar: src\/b\.ts is changed elsewhere/,
  );
  assert.deepEqual(calls().map((l) => l.split('|')[1]), ['radar --json src/a.ts', 'radar --json src/b.ts']);
});

test('a context without ctx.tool.hook loads, warns and checks nothing', async (t) => {
  const warn = t.mock.method(console, 'warn', () => {});
  await plugin.setup({ location: { directory: repo } });
  await plugin.setup(undefined);
  assert.equal(warn.mock.callCount(), 2);
  assert.match(warn.mock.calls[0].arguments[0], /no `ctx\.tool\.hook`/);
});

// Tool inputs as OpenCode 2.5.1 sends them (yonk-215m): the input schemas of
// the built-in tools in `@opencode/core@2.5.1`
// dist/types/tool/plugin/*.d.ts, which are also the schemas the real
// `opencode v2.5.1` binary sends to the model. Only `edit`, `write` and
// `patch` change files; the other built-ins must never reach radar.
test('OpenCode 2.5.1 built-in tool inputs: edit, write and patch are checked, the rest skipped', { skip: !unix }, async () => {
  process.env.YONK_BIN = stub('clear', CLEAR, 0);
  const fire = await setup();
  const patchText = '*** Begin Patch\n*** Update File: src/a.ts\n@@\n-  return 1;\n+  return 2;\n*** Move to: src/c.ts\n*** Delete File: src/d.ts\n*** End Patch';
  for (const [tool, input, expected] of [
    ['edit', { path: 'src/a.ts', oldString: 'return 1', newString: 'return 2', replaceAll: false }, ['src/a.ts']],
    ['edit', { path: path.join(repo, 'src/a.ts'), oldString: 'a', newString: 'b' }, ['src/a.ts']],
    ['write', { path: 'src/new.ts', content: 'export {};\n' }, ['src/new.ts']],
    ['patch', { patchText }, ['src/a.ts', 'src/c.ts', 'src/d.ts']],
    ['read', { path: 'src/a.ts', offset: 1, limit: 10 }, []],
    ['glob', { path: 'src', pattern: '*.ts' }, []],
    ['grep', { path: 'src', pattern: 'foo' }, []],
    ['shell', { command: 'echo hi > src/a.ts', workdir: repo }, []],
    ['execute', { code: 'await tools.opencode.worktree_list({})' }, []],
  ]) {
    rmSync(callsFile, { force: true });
    await fire(tool, input);
    assert.deepEqual(calls().map((l) => l.split('|')[1]), expected.map((p) => `radar --json ${p}`), `${tool} ${JSON.stringify(input)}`);
  }
});

test('the radar core is identical in the V1 and V2 plugins', () => {
  const core = (file) => {
    const src = readFileSync(file, 'utf8');
    const begin = src.indexOf('// ---- radar core: begin');
    const end = src.indexOf('// ---- radar core: end ----');
    assert.ok(begin >= 0 && end > begin, `core markers missing in ${file}`);
    return src.slice(begin, end);
  };
  assert.equal(core(path.join(here, 'yonk-radar.ts')), core(path.join(here, '../plugin/yonk-radar.ts')));
});

// End to end with the real binary: set YONK_TEST_BIN to a built `yonk`
// (crates/yonk/tests/opencode_plugin.rs does). `alpha` commits a change to
// foo in a worktree; the plugin, editing from `main`, must block once.
const realBin = process.env.YONK_TEST_BIN;
test('real yonk radar (V2): a change in another worktree blocks the edit', { skip: !realBin && 'YONK_TEST_BIN not set' }, async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'yonk-opencode-v2-e2e-'));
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
    const fire = await setup(fakeCtx(main));
    const edit = (p) => fire('edit', { path: p, oldString: 'return 1', newString: 'return 3' }, 'e2e');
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

test('release builds require the real OpenCode test against the latest stable CLI', () => {
  const workflow = readFileSync(path.resolve(here, '../../../.github/workflows/release.yml'), 'utf8');
  const job = workflow.match(/^  opencode:\n((?:    .*\n|\n)+)/m)?.[1] ?? '';
  assert.match(job, /npm install .*@opencode\/cli@latest\s/);
  assert.match(job, /export OPENCODE_TEST_BIN=.*\/opencode"\s/);
  assert.match(job, /node --test integrations\/opencode\/plugin-v2\/yonk-radar\.test\.mjs/);
  assert.match(workflow, /^  check-version:\n    needs: opencode$/m);
});

// Opt-in end to end with a real OpenCode 2 (yonk-215m): set OPENCODE_TEST_BIN
// to an `opencode` 2.x binary (`npm install @opencode/cli`; checked with
// 2.5.1). OpenCode runs standalone with a throwaway HOME and a local mock
// OpenAI-compatible model that asks for one tool call, so it needs no account,
// API key or network. The plugin is installed in `.opencode/plugins/`, and the
// stubbed `yonk` reports a clash: the real edit, write and patch tools must
// fail with radar's message and leave the file alone. Required on release tags.
const opencodeBin = process.env.OPENCODE_TEST_BIN;
test('real OpenCode 2 (OPENCODE_TEST_BIN): edit, write and patch are blocked', { skip: (!unix && 'needs a POSIX shell') || (!opencodeBin && 'OPENCODE_TEST_BIN not set'), timeout: 300_000 }, async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'yonk-opencode-v2-real-'));
  let toolCall = null;
  const server = createServer((req, res) => {
    let body = '';
    req.on('data', (c) => (body += c));
    req.on('end', () => {
      let parsed = {};
      try { parsed = JSON.parse(body); } catch {}
      const answered = (parsed.messages ?? []).some((m) => m.role === 'tool');
      const base = { id: 'c1', object: 'chat.completion.chunk', created: 1, model: parsed.model };
      const delta = answered || !Array.isArray(parsed.tools)
        ? [{ role: 'assistant', content: 'done' }, 'stop']
        : [{ role: 'assistant', tool_calls: [{ index: 0, id: 'call_1', type: 'function', function: { name: toolCall.tool, arguments: JSON.stringify(toolCall.input) } }] }, 'tool_calls'];
      const chunks = [
        { ...base, choices: [{ index: 0, delta: delta[0], finish_reason: null }] },
        { ...base, choices: [{ index: 0, delta: {}, finish_reason: delta[1] }] },
        { ...base, choices: [], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } },
      ];
      res.writeHead(200, { 'content-type': 'text/event-stream' });
      for (const c of chunks) res.write(`data: ${JSON.stringify(c)}\n\n`);
      res.end('data: [DONE]\n\n');
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const home = path.join(dir, 'home');
    const proj = path.join(dir, 'proj');
    mkdirSync(path.join(proj, '.opencode/plugins'), { recursive: true });
    mkdirSync(path.join(proj, 'src'));
    mkdirSync(home);
    const original = 'export function foo() {\n  return 1;\n}\n';
    writeFileSync(path.join(proj, 'src/a.ts'), original);
    writeFileSync(path.join(proj, '.opencode/plugins/yonk-radar.ts'), readFileSync(path.join(here, 'yonk-radar.ts')));
    // `gpt-5-*` models get `patch` instead of `edit`/`write` in OpenCode 2.
    const model = { capabilities: { tools: true, input: ['text'], output: ['text'] } };
    writeFileSync(path.join(proj, 'opencode.json'), JSON.stringify({
      providers: {
        mock: {
          package: '@opencode/ai/providers/openai-compatible',
          settings: { baseURL: `http://127.0.0.1:${server.address().port}/v1`, apiKey: 'not-a-key' },
          models: { 'plain-1': model, 'gpt-5-mock': model },
        },
      },
    }));
    execFileSync('git', ['init', '-q'], { cwd: proj });
    const env = {
      PATH: process.env.PATH,
      HOME: home,
      XDG_CONFIG_HOME: path.join(home, '.config'),
      XDG_DATA_HOME: path.join(home, '.local/share'),
      XDG_STATE_HOME: path.join(home, '.local/state'),
      XDG_CACHE_HOME: path.join(home, '.cache'),
      YONK_BIN: stub('clash', CLASH, 2),
    };
    const patchText = '*** Begin Patch\n*** Update File: src/a.ts\n@@\n-  return 1;\n+  return 2;\n*** End Patch';
    for (const [modelID, tool, input] of [
      ['plain-1', 'edit', { path: 'src/a.ts', oldString: 'return 1', newString: 'return 2' }],
      ['plain-1', 'write', { path: path.join(proj, 'src/a.ts'), content: 'x\n' }],
      ['gpt-5-mock', 'patch', { patchText }],
    ]) {
      toolCall = { tool, input };
      rmSync(callsFile, { force: true });
      const stdout = await new Promise((resolve, reject) => {
        execFile(
          opencodeBin,
          ['run', '--standalone', '--auto', '-m', `mock/${modelID}`, '--format', 'json', `use ${tool}`],
          { cwd: proj, env, timeout: 120_000, maxBuffer: 16 * 1024 * 1024 },
          (err, out, errOut) => (err ? reject(new Error(`${err.message}\n${errOut}`)) : resolve(out)),
        );
      });
      const uses = stdout.split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter((e) => e.type === 'tool_use');
      assert.equal(uses.length, 1, `${tool}: ${stdout}`);
      const { part } = uses[0];
      assert.equal(part.tool, tool);
      assert.equal(part.state.status, 'error', `${tool}: ${JSON.stringify(part.state)}`);
      assert.match(part.state.error, /^yonk radar: src\/a\.ts is changed elsewhere; coordinate before editing\./);
      assert.deepEqual(calls().map((l) => l.split('|')[1]), ['radar --json src/a.ts'], tool);
      assert.equal(readFileSync(path.join(proj, 'src/a.ts'), 'utf8'), original, `${tool} changed the file`);
    }
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
