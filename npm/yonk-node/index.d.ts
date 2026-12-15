// Types for yonk-node. Mirrors the #[napi] glue in crates/yonk-node/src/node.rs.

export interface MergeInput {
  base: string;
  ours: string;
  theirs: string;
  /** Path of the file in the repo; picks the language, like git's %P. */
  path: string;
  /** Conflict-marker length (0 or unset: 7). */
  markerSize?: number;
  /** "merge" (default), "diff3" or "zdiff3". */
  conflictStyle?: string;
}

export interface EntityCounts {
  total: number;
  ours: number;
  theirs: number;
  both: number;
  conflicted: number;
}

export interface MergeReport {
  /** "trivial", "entity", "git-identical" or "line:<reason>", as `yonk stats` names them. */
  strategy: string;
  fallbackReason?: string;
  entities?: EntityCounts;
  lineConflicts?: number;
}

export interface MergeResult {
  text: string;
  conflicts: number;
  clean: boolean;
  report: MergeReport;
}

export interface Entity {
  kind: string;
  name: string;
  start: number;
  end: number;
  startLine: number;
  endLine: number;
}

/** Merge three versions of a file in-process, like `yonk merge`. Throws an Error with a `code` on bad input. */
export function merge(input: MergeInput): MergeResult;

/** Parse a file into its top-level entities; `path` picks the language. */
export function parseEntities(text: string, path: string): Entity[];
