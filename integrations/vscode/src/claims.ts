// Pure logic of the Yonk extension: parse `yonk who --json` and
// `yonk radar --json`, and work out which lines of a file to decorate.
// No `vscode` import here, so the unit tests run in plain Node.

/** A live claim, as printed by `yonk who --json`. */
export interface Claim {
  agent: string;
  branch: string;
  /** Repo-relative path with `/` separators. */
  path: string;
  /** Symbol (`foo`, `Class.method`, `Class::method`); undefined for a whole-file claim. */
  symbol?: string;
  /** Unix seconds. */
  createdAt: number;
  ttlSecs: number;
}

/** One hit of `yonk radar --json` (schema version 1). */
export interface RadarHit {
  source: string;
  branch: string;
  worktree?: string;
  agent: string;
  time: number;
  path: string;
  /** Entity name (`Class.method`); undefined for a file-level hit. */
  entity?: string;
  kind?: string;
  change: string;
  uncommitted: boolean;
}

export interface RadarReport {
  path: string;
  clear: boolean;
  hits: RadarHit[];
  warnings: string[];
}

/** A named span of a document, 0-based inclusive lines. */
export interface SymbolSpan {
  /** Qualified name, segments joined by `.` (`Class.method`). */
  name: string;
  startLine: number;
  endLine: number;
}

/** A line range to decorate, 0-based inclusive. */
export interface LineRange {
  startLine: number;
  endLine: number;
}

export type MarkerKind = 'claim' | 'radar';

/** One thing to show on a line: who holds or changed which symbol. */
export interface Marker {
  kind: MarkerKind;
  /** undefined: the whole file. */
  symbol?: string;
  agent: string;
  branch: string;
  /** One-line, plain-text description for the hover. */
  text: string;
  range: LineRange;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' ? v : undefined;
}

function num(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) ? v : 0;
}

/** Repo-relative path in one spelling: `/` separators, no leading `./`. */
export function normalizePath(p: string): string {
  let out = p.replace(/\\/g, '/');
  while (out.startsWith('./')) {
    out = out.slice(2);
  }
  return out;
}

/**
 * Parse `yonk who --json` output. Entries that lack an agent or a path are
 * skipped rather than failing the whole list. Accepts the versioned
 * `yonk/who` document (`{"schema": "yonk/who", "claims": [...]}`) and the
 * bare array older yonk versions print. Throws on anything else, so the
 * caller can report a broken or too-old yonk.
 */
export function parseWho(json: string): Claim[] {
  const parsed: unknown = JSON.parse(json);
  const data = isObject(parsed) ? parsed.claims : parsed;
  if (!Array.isArray(data)) {
    throw new Error('yonk who --json: expected a JSON array or a yonk/who document');
  }
  const out: Claim[] = [];
  for (const item of data) {
    if (!isObject(item)) {
      continue;
    }
    const agent = str(item.agent);
    const path = str(item.path);
    if (!agent || !path) {
      continue;
    }
    const symbol = str(item.symbol);
    out.push({
      agent,
      branch: str(item.branch) ?? '',
      path: normalizePath(path),
      symbol: symbol ? symbol : undefined,
      createdAt: num(item.created_at),
      ttlSecs: num(item.ttl_secs),
    });
  }
  return out;
}

/**
 * Parse `yonk radar --json` output. Throws on text that is not a radar
 * report object. Malformed hits are skipped.
 */
export function parseRadar(json: string): RadarReport {
  const data: unknown = JSON.parse(json);
  if (!isObject(data) || !Array.isArray(data.hits)) {
    throw new Error('yonk radar --json: expected a report object with "hits"');
  }
  const hits: RadarHit[] = [];
  for (const h of data.hits) {
    if (!isObject(h)) {
      continue;
    }
    const path = str(h.path);
    if (!path) {
      continue;
    }
    hits.push({
      source: str(h.source) ?? '',
      branch: str(h.branch) ?? '',
      worktree: str(h.worktree),
      agent: str(h.agent) ?? '',
      time: num(h.time),
      path: normalizePath(path),
      entity: str(h.entity) || undefined,
      kind: str(h.kind),
      change: str(h.change) ?? 'changed',
      uncommitted: h.uncommitted === true,
    });
  }
  const warnings = Array.isArray(data.warnings)
    ? data.warnings.filter((w): w is string => typeof w === 'string')
    : [];
  return {
    path: normalizePath(str(data.path) ?? ''),
    clear: data.clear === true || hits.length === 0,
    hits,
    warnings,
  };
}

/**
 * Interpret a finished `yonk radar --json` run. Exit 0 (clear) and 2 (hits)
 * carry a report; anything else is an error, returned as undefined.
 */
export function radarFromRun(exitCode: number | null, stdout: string): RadarReport | undefined {
  if (exitCode !== 0 && exitCode !== 2) {
    return undefined;
  }
  try {
    return parseRadar(stdout);
  } catch {
    return undefined;
  }
}

/** `Class::method`, `Class.method` and `Class#method` all become `Class.method`. */
export function normalizeSymbol(symbol: string): string {
  return symbol.replace(/::|#/g, '.');
}

function lastSegment(name: string): string {
  const i = name.lastIndexOf('.');
  return i < 0 ? name : name.slice(i + 1);
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Find the definition line of `name` by text when no symbol provider knows
 * it: `function name`, `def name`, `func (r *T) name`, `class name`,
 * `const name =`, or a method `name(` at the start of a line.
 */
export function findDefinitionLine(lines: readonly string[], name: string): number | undefined {
  const n = escapeRegExp(name);
  const decl = new RegExp(
    String.raw`^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?` +
      String.raw`(?:function\*?|def|func|class|interface|type|enum|const|let|var)\s+` +
      String.raw`(?:\([^)]*\)\s*)?\*?${n}\b`,
  );
  const method = new RegExp(
    String.raw`^\s*(?:(?:public|private|protected|static|readonly|async|override|get|set)\s+)*\*?${n}\s*[(<]`,
  );
  for (let i = 0; i < lines.length; i++) {
    if (decl.test(lines[i])) {
      return i;
    }
  }
  for (let i = 0; i < lines.length; i++) {
    if (method.test(lines[i])) {
      return i;
    }
  }
  return undefined;
}

/**
 * Lines to decorate for `symbol` in a document. Prefers the editor's symbol
 * spans (exact qualified name, then a unique match on the last segment),
 * then a text search for the definition. A whole-file target, or a symbol
 * that can't be found, maps to the first line so the warning is never lost.
 */
export function rangeForSymbol(
  symbol: string | undefined,
  spans: readonly SymbolSpan[],
  lines: readonly string[],
): LineRange {
  const fileLevel: LineRange = { startLine: 0, endLine: 0 };
  if (!symbol) {
    return fileLevel;
  }
  const want = normalizeSymbol(symbol);
  const exact = spans.find((s) => normalizeSymbol(s.name) === want);
  if (exact) {
    return { startLine: exact.startLine, endLine: Math.max(exact.startLine, exact.endLine) };
  }
  const last = lastSegment(want);
  const byLast = spans.filter((s) => lastSegment(normalizeSymbol(s.name)) === last);
  if (byLast.length === 1) {
    const s = byLast[0];
    return { startLine: s.startLine, endLine: Math.max(s.startLine, s.endLine) };
  }
  const line = findDefinitionLine(lines, last);
  if (line !== undefined) {
    return { startLine: line, endLine: line };
  }
  return fileLevel;
}

/** "12m", "3h", "2d": a short human duration. */
export function shortDuration(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) {
    return `${s}s`;
  }
  if (s < 3600) {
    return `${Math.floor(s / 60)}m`;
  }
  if (s < 86400) {
    return `${Math.floor(s / 3600)}h`;
  }
  return `${Math.floor(s / 86400)}d`;
}

function claimText(c: Claim, nowSecs: number): string {
  const what = c.symbol ? normalizeSymbol(c.symbol) : 'this file';
  const on = c.branch ? ` on ${c.branch}` : '';
  const left = c.ttlSecs > 0 ? `, expires in ${shortDuration(c.createdAt + c.ttlSecs - nowSecs)}` : '';
  return `${what} is claimed by ${c.agent}${on}${left}`;
}

function hitText(h: RadarHit): string {
  const what = h.entity ? `${h.kind ? h.kind + ' ' : ''}${h.entity}` : 'this file';
  const change = h.change === 'file' ? 'changed' : h.change;
  const on = h.branch ? ` on ${h.branch}` : '';
  const by = h.agent && h.agent !== h.worktree ? ` by ${h.agent}` : '';
  const where = h.worktree ? ` (${h.worktree})` : '';
  const pending = h.uncommitted ? ', uncommitted' : '';
  return `${what} ${change}${on}${by}${where}${pending}`;
}

/**
 * Markers for one file: its live claims (other agents' and this one's) and
 * radar hits, each placed on the lines of the symbol it names. Claims and
 * hits for other paths are ignored. Radar's own `claimed` hits are dropped
 * when `yonk who` already lists the same claim, so a claim shows once.
 */
export function markersFor(
  relPath: string,
  claims: readonly Claim[],
  radar: RadarReport | undefined,
  spans: readonly SymbolSpan[],
  lines: readonly string[],
  nowSecs: number,
): Marker[] {
  const path = normalizePath(relPath);
  const out: Marker[] = [];
  const claimKeys = new Set<string>();
  for (const c of claims) {
    if (c.path !== path) {
      continue;
    }
    if (c.ttlSecs > 0 && c.createdAt + c.ttlSecs <= nowSecs) {
      continue;
    }
    claimKeys.add(`${c.agent}\u0000${c.symbol ? normalizeSymbol(c.symbol) : ''}`);
    out.push({
      kind: 'claim',
      symbol: c.symbol,
      agent: c.agent,
      branch: c.branch,
      text: claimText(c, nowSecs),
      range: rangeForSymbol(c.symbol, spans, lines),
    });
  }
  for (const h of radar?.hits ?? []) {
    if (h.path !== path) {
      continue;
    }
    if (h.change === 'claimed' && claimKeys.has(`${h.agent}\u0000${h.entity ? normalizeSymbol(h.entity) : ''}`)) {
      continue;
    }
    out.push({
      kind: 'radar',
      symbol: h.entity,
      agent: h.agent,
      branch: h.branch,
      text: hitText(h),
      range: rangeForSymbol(h.entity, spans, lines),
    });
  }
  return out;
}

/** Markers grouped by the line their decoration sits on (the range start). */
export function groupByLine(markers: readonly Marker[]): Map<number, Marker[]> {
  const out = new Map<number, Marker[]>();
  for (const m of markers) {
    const list = out.get(m.range.startLine);
    if (list) {
      list.push(m);
    } else {
      out.set(m.range.startLine, [m]);
    }
  }
  return out;
}
