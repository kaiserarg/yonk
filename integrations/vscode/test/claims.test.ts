// Unit tests for the JSON parsing and decoration ranges (bead yonk-dff.16).
// Run with `npm test`: plain Node test runner, no VS Code instance needed.

import { test } from 'node:test';
import * as assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import * as path from 'node:path';
import {
  findDefinitionLine,
  groupByLine,
  markersFor,
  normalizePath,
  parseRadar,
  parseWho,
  radarFromRun,
  rangeForSymbol,
  shortDuration,
  SymbolSpan,
} from '../src/claims';

const NOW = 1_700_000_000;

// Exactly what `yonk who --json` prints (serde of yonk_core::claims::Claim).
const WHO_JSON = `[
  {
    "agent": "agent-alpha",
    "branch": "agent/alpha",
    "path": "src/a.ts",
    "symbol": "foo",
    "created_at": ${NOW - 60},
    "ttl_secs": 1800
  },
  {
    "agent": "agent-beta",
    "branch": "agent/beta",
    "path": "src/a.ts",
    "created_at": ${NOW - 10},
    "ttl_secs": 3600
  },
  {
    "agent": "agent-gamma",
    "branch": "agent/gamma",
    "path": "src/other.py",
    "symbol": "Greeter::hello",
    "created_at": ${NOW},
    "ttl_secs": 600
  }
]`;

// What `yonk radar --json src/a.ts` prints (schema version 1).
const RADAR_JSON = `{
  "version": 1,
  "path": "src/a.ts",
  "symbol": null,
  "clear": false,
  "checked": { "worktrees": 2, "branches": 1, "claims": 1 },
  "hits": [
    {
      "source": "worktree",
      "branch": "agent/delta",
      "worktree": "/work/delta",
      "agent": "agent-delta",
      "time": ${NOW - 5},
      "path": "src/a.ts",
      "entity": "Shape.area",
      "kind": "method",
      "change": "modified",
      "uncommitted": true,
      "theirs": "area() { return 0; }"
    },
    {
      "source": "branch",
      "branch": "feature/x",
      "worktree": null,
      "agent": "Dev <dev@example.com>",
      "time": ${NOW - 100},
      "path": "src/a.ts",
      "entity": null,
      "kind": null,
      "change": "file",
      "uncommitted": false,
      "theirs": null
    },
    {
      "source": "claim",
      "branch": "agent/alpha",
      "worktree": null,
      "agent": "agent-alpha",
      "time": ${NOW - 60},
      "path": "src/a.ts",
      "entity": "foo",
      "kind": null,
      "change": "claimed",
      "uncommitted": false,
      "theirs": null
    }
  ],
  "warnings": ["skipped agent/old: unrelated history"]
}`;

const SOURCE = [
  "import { x } from './x';", // 0
  '', // 1
  'export function foo(a: number) {', // 2
  '  return a + 1;', // 3
  '}', // 4
  '', // 5
  'export class Shape {', // 6
  '  constructor() {}', // 7
  '  area(): number {', // 8
  '    return 1;', // 9
  '  }', // 10
  '}', // 11
];

const SPANS: SymbolSpan[] = [
  { name: 'foo', startLine: 2, endLine: 4 },
  { name: 'Shape', startLine: 6, endLine: 11 },
  { name: 'Shape.constructor', startLine: 7, endLine: 7 },
  { name: 'Shape.area', startLine: 8, endLine: 10 },
];

test('parseWho reads every field of yonk who --json', () => {
  const claims = parseWho(WHO_JSON);
  assert.equal(claims.length, 3);
  assert.deepEqual(claims[0], {
    agent: 'agent-alpha',
    branch: 'agent/alpha',
    path: 'src/a.ts',
    symbol: 'foo',
    createdAt: NOW - 60,
    ttlSecs: 1800,
  });
  assert.equal(claims[1].symbol, undefined, 'whole-file claim has no symbol');
  assert.equal(claims[2].symbol, 'Greeter::hello');
});

test('parseWho handles empty output and skips malformed entries', () => {
  assert.deepEqual(parseWho('[]'), []);
  const claims = parseWho(
    JSON.stringify([
      null,
      42,
      { branch: 'b', path: 'a.ts' }, // no agent
      { agent: 'x' }, // no path
      { agent: 'x', path: '.\\src\\win.ts', symbol: '' },
    ]),
  );
  assert.equal(claims.length, 1);
  assert.equal(claims[0].path, 'src/win.ts');
  assert.equal(claims[0].symbol, undefined);
  assert.equal(claims[0].branch, '');
  assert.equal(claims[0].createdAt, 0);
});

test('parseWho reads the versioned yonk/who document', () => {
  const doc = JSON.stringify({
    schema: 'yonk/who',
    schema_version: 1,
    claims: JSON.parse(WHO_JSON),
  });
  assert.deepEqual(parseWho(doc), parseWho(WHO_JSON));
  assert.deepEqual(parseWho('{"schema":"yonk/who","schema_version":1,"claims":[]}'), []);
});

test('parseWho rejects output that is not a JSON array', () => {
  for (const bad of ['', 'no live claims', '{}', '{"agent":"x"}', 'null']) {
    assert.throws(() => parseWho(bad), Error, bad);
  }
});

test('parseRadar reads hits, nulls and warnings', () => {
  const r = parseRadar(RADAR_JSON);
  assert.equal(r.path, 'src/a.ts');
  assert.equal(r.clear, false);
  assert.equal(r.hits.length, 3);
  assert.deepEqual(r.hits[0], {
    source: 'worktree',
    branch: 'agent/delta',
    worktree: '/work/delta',
    agent: 'agent-delta',
    time: NOW - 5,
    path: 'src/a.ts',
    entity: 'Shape.area',
    kind: 'method',
    change: 'modified',
    uncommitted: true,
  });
  assert.equal(r.hits[1].entity, undefined, 'file-level hit');
  assert.equal(r.hits[1].worktree, undefined);
  assert.deepEqual(r.warnings, ['skipped agent/old: unrelated history']);
});

test('parseRadar on a clear report and on garbage', () => {
  const clear = parseRadar(
    '{"version":1,"path":"a.go","symbol":null,"clear":true,"checked":{"worktrees":0,"branches":0,"claims":0},"hits":[],"warnings":[]}',
  );
  assert.equal(clear.clear, true);
  assert.deepEqual(clear.hits, []);
  for (const bad of ['', '[]', '{"hits":3}', 'clear: no other branch changed a.go']) {
    assert.throws(() => parseRadar(bad), Error, bad);
  }
});

test('radarFromRun: exit 0 and 2 carry a report, anything else is an error', () => {
  assert.equal(radarFromRun(2, RADAR_JSON)?.hits.length, 3);
  assert.equal(radarFromRun(0, '{"path":"a","clear":true,"hits":[],"warnings":[]}')?.clear, true);
  assert.equal(radarFromRun(1, RADAR_JSON), undefined);
  assert.equal(radarFromRun(null, RADAR_JSON), undefined, 'killed or not found');
  assert.equal(radarFromRun(2, 'not json'), undefined);
});

test('rangeForSymbol: table of symbol lookups', () => {
  const cases: Array<[string | undefined, SymbolSpan[], number, number]> = [
    // [symbol, spans, startLine, endLine]
    [undefined, SPANS, 0, 0], // whole file: first line
    ['foo', SPANS, 2, 4], // exact span
    ['Shape.area', SPANS, 8, 10], // qualified span
    ['Shape::area', SPANS, 8, 10], // Rust-style separator from a claim
    ['Shape#area', SPANS, 8, 10],
    ['area', SPANS, 8, 10], // unique last segment
    ['foo', [], 2, 2], // no symbol provider: text search finds the definition
    ['Shape.area', [], 8, 8], // method by text
    ['Shape', [], 6, 6],
    ['missing', SPANS, 0, 0], // not found: file level, never lost
  ];
  for (const [symbol, spans, start, end] of cases) {
    assert.deepEqual(rangeForSymbol(symbol, spans, SOURCE), { startLine: start, endLine: end }, String(symbol));
  }
});

test('rangeForSymbol: ambiguous last segment falls back to the text search', () => {
  const spans: SymbolSpan[] = [
    { name: 'A.run', startLine: 1, endLine: 2 },
    { name: 'B.run', startLine: 4, endLine: 5 },
  ];
  const lines = ['class A {', '  run() {}', '}', 'class B {', '  run() {}', '}'];
  assert.deepEqual(rangeForSymbol('A.run', spans, lines), { startLine: 1, endLine: 2 });
  // "C.run" names neither span; the text search finds the first `run(`.
  assert.deepEqual(rangeForSymbol('C.run', spans, lines), { startLine: 1, endLine: 1 });
});

test('findDefinitionLine across TS, Python and Go', () => {
  const table: Array<[string[], string, number | undefined]> = [
    [['x = 1', 'def greet(name):', '    pass'], 'greet', 1],
    [['class Greeter:', '    def hello(self):'], 'hello', 1],
    [['package main', 'func (s *Server) Start() error {'], 'Start', 1],
    [['package main', 'func Start() {}'], 'Start', 1],
    [['export default async function handler(req) {'], 'handler', 0],
    [['export const fooBar = () => 1;', 'export const foo = () => 2;'], 'foo', 1],
    [['  private static async load<T>(x: T) {'], 'load', 0],
    [['type Point struct {', '}'], 'Point', 0],
    [['call(foo)', 'x.foo()'], 'foo', undefined],
    [['function a$b() {}'], 'a$b', 0], // regex characters in names are escaped
  ];
  for (const [lines, name, want] of table) {
    assert.equal(findDefinitionLine(lines, name), want, `${name} in ${JSON.stringify(lines)}`);
  }
});

test('markersFor: claims and radar hits on their function lines', () => {
  const claims = parseWho(WHO_JSON);
  const radar = parseRadar(RADAR_JSON);
  const markers = markersFor('src/a.ts', claims, radar, SPANS, SOURCE, NOW);

  // gamma's claim is on another file; radar's "claimed" hit for agent-alpha
  // duplicates the who claim and is dropped.
  assert.deepEqual(
    markers.map((m) => [m.kind, m.agent, m.range.startLine, m.range.endLine]),
    [
      ['claim', 'agent-alpha', 2, 4],
      ['claim', 'agent-beta', 0, 0],
      ['radar', 'agent-delta', 8, 10],
      ['radar', 'Dev <dev@example.com>', 0, 0],
    ],
  );
  assert.equal(markers[0].text, 'foo is claimed by agent-alpha on agent/alpha, expires in 29m');
  assert.equal(markers[1].text, 'this file is claimed by agent-beta on agent/beta, expires in 59m');
  assert.equal(
    markers[2].text,
    'method Shape.area modified on agent/delta by agent-delta (/work/delta), uncommitted',
  );
  assert.equal(markers[3].text, 'this file changed on feature/x by Dev <dev@example.com>');
});

test('markersFor: path spelling, expiry and no radar', () => {
  const claims = parseWho(WHO_JSON);
  // Windows-style relative path matches the same claims.
  assert.equal(markersFor('.\\src\\a.ts', claims, undefined, SPANS, SOURCE, NOW).length, 2);
  // An expired claim (who already filters these, but a stale run might not) is hidden.
  assert.equal(markersFor('src/a.ts', claims, undefined, SPANS, SOURCE, NOW + 1800).length, 1);
  // A file nobody touches gets nothing.
  assert.deepEqual(markersFor('src/none.ts', claims, parseRadar(RADAR_JSON), SPANS, SOURCE, NOW), []);
});

test('markersFor: a radar claim hit not listed by who still shows', () => {
  const radar = parseRadar(RADAR_JSON);
  const markers = markersFor('src/a.ts', [], radar, SPANS, SOURCE, NOW);
  const claimed = markers.find((m) => m.agent === 'agent-alpha');
  assert.ok(claimed);
  assert.equal(claimed.kind, 'radar');
  assert.deepEqual(claimed.range, { startLine: 2, endLine: 4 });
  assert.equal(claimed.text, 'foo claimed on agent/alpha by agent-alpha');
});

test('groupByLine puts markers that share a start line together', () => {
  const markers = markersFor('src/a.ts', parseWho(WHO_JSON), parseRadar(RADAR_JSON), SPANS, SOURCE, NOW);
  const groups = groupByLine(markers);
  assert.deepEqual([...groups.keys()].sort((a, b) => a - b), [0, 2, 8]);
  assert.deepEqual(
    groups.get(0)?.map((m) => m.agent),
    ['agent-beta', 'Dev <dev@example.com>'],
  );
});

test('small helpers', () => {
  assert.equal(normalizePath('./a/./b.ts'), 'a/./b.ts');
  assert.equal(normalizePath('src\\x.go'), 'src/x.go');
  assert.equal(shortDuration(-5), '0s');
  assert.equal(shortDuration(59), '59s');
  assert.equal(shortDuration(61), '1m');
  assert.equal(shortDuration(7200), '2h');
  assert.equal(shortDuration(200000), '2d');
});

// Captured from a real `yonk who --json` / `yonk radar --json` run: claim
// `a.ts::bar` as alpha, and another worktree edits `foo` without committing.
// Tests run from out/test, so fixtures resolve against the package root.
const FIXTURES = path.join(__dirname, '..', '..', 'test', 'fixtures');

test('fixtures from a real yonk run decorate foo (radar) and bar (claim)', () => {
  const read = (f: string) => readFileSync(path.join(FIXTURES, f), 'utf8');
  const claims = parseWho(read('who.json'));
  const radar = radarFromRun(2, read('radar.json'));
  assert.ok(radar);
  const lines = read('a.ts').split('\n');
  const now = claims[0].createdAt + 1;
  const markers = markersFor('a.ts', claims, radar, [], lines, now);
  assert.deepEqual(
    markers.map((m) => [m.kind, m.symbol, m.range.startLine]),
    [
      ['claim', 'bar', 3],
      ['radar', 'foo', 0],
    ],
  );
  assert.equal(markers[1].text, 'function foo modified on agent/x (/work/w2), uncommitted');
});
