// VS Code / Cursor glue: run `yonk who --json` and `yonk radar --json` on
// file open and save, and decorate the functions other agents hold or changed.
// Local only: the extension spawns the yonk binary and git, never the network.

import { execFile } from 'node:child_process';
import * as path from 'node:path';
import * as vscode from 'vscode';
import {
  Claim,
  Marker,
  RadarReport,
  SymbolSpan,
  groupByLine,
  markersFor,
  normalizePath,
  parseWho,
  radarFromRun,
} from './claims';

interface RunResult {
  code: number | null;
  stdout: string;
  stderr: string;
}

function run(cmd: string, args: string[], cwd: string, timeoutMs: number): Promise<RunResult> {
  return new Promise((resolve) => {
    execFile(
      cmd,
      args,
      { cwd, timeout: timeoutMs, maxBuffer: 16 * 1024 * 1024, windowsHide: true },
      (err, stdout, stderr) => {
        let code: number | null = 0;
        if (err) {
          const c = (err as { code?: unknown }).code;
          code = typeof c === 'number' ? c : null;
        }
        resolve({ code, stdout: String(stdout), stderr: String(stderr) });
      },
    );
  });
}

interface Settings {
  enabled: boolean;
  bin: string;
  radar: boolean;
  timeoutMs: number;
}

function settings(): Settings {
  const c = vscode.workspace.getConfiguration('yonk');
  return {
    enabled: c.get<boolean>('enabled', true),
    bin: c.get<string>('path', 'yonk').trim() || 'yonk',
    radar: c.get<boolean>('radar', true),
    timeoutMs: Math.max(500, c.get<number>('timeoutMs', 10000)),
  };
}

function flattenSymbols(
  symbols: readonly (vscode.DocumentSymbol | vscode.SymbolInformation)[] | undefined,
): SymbolSpan[] {
  const out: SymbolSpan[] = [];
  const walk = (list: readonly vscode.DocumentSymbol[], prefix: string) => {
    for (const s of list) {
      const name = prefix ? `${prefix}.${s.name}` : s.name;
      out.push({ name, startLine: s.range.start.line, endLine: s.range.end.line });
      walk(s.children ?? [], name);
    }
  };
  for (const s of symbols ?? []) {
    if ('children' in s) {
      walk([s], '');
    } else {
      const name = s.containerName ? `${s.containerName}.${s.name}` : s.name;
      const r = s.location.range;
      out.push({ name, startLine: r.start.line, endLine: r.end.line });
    }
  }
  return out;
}

class YonkDecorator implements vscode.Disposable {
  private readonly claimType: vscode.TextEditorDecorationType;
  private readonly radarType: vscode.TextEditorDecorationType;
  private readonly output = vscode.window.createOutputChannel('Yonk');
  /** Markers per document URI, from the last run. */
  private readonly markers = new Map<string, Marker[]>();
  /** Repo root per directory (undefined: not in a git repository). */
  private readonly roots = new Map<string, string | undefined>();
  private readonly pending = new Map<string, Promise<void>>();
  private radarMissing = false;
  private whoFailedNoted = false;

  constructor(context: vscode.ExtensionContext) {
    this.claimType = vscode.window.createTextEditorDecorationType({
      gutterIconPath: context.asAbsolutePath('media/claim.svg'),
      gutterIconSize: 'contain',
      overviewRulerColor: new vscode.ThemeColor('editorInfo.foreground'),
      overviewRulerLane: vscode.OverviewRulerLane.Left,
      isWholeLine: true,
    });
    this.radarType = vscode.window.createTextEditorDecorationType({
      gutterIconPath: context.asAbsolutePath('media/radar.svg'),
      gutterIconSize: 'contain',
      overviewRulerColor: new vscode.ThemeColor('editorWarning.foreground'),
      overviewRulerLane: vscode.OverviewRulerLane.Left,
      isWholeLine: true,
    });
  }

  dispose(): void {
    this.claimType.dispose();
    this.radarType.dispose();
    this.output.dispose();
  }

  clearCaches(): void {
    this.roots.clear();
    this.radarMissing = false;
    this.whoFailedNoted = false;
  }

  /** Re-run yonk for a document and redraw its editors. */
  refresh(doc: vscode.TextDocument): Promise<void> {
    const key = doc.uri.toString();
    const running = this.pending.get(key);
    if (running) {
      return running;
    }
    const p = this.update(doc)
      .catch((err: unknown) => this.output.appendLine(`error: ${String(err)}`))
      .finally(() => this.pending.delete(key));
    this.pending.set(key, p);
    return p;
  }

  private async repoRoot(dir: string, s: Settings): Promise<string | undefined> {
    if (this.roots.has(dir)) {
      return this.roots.get(dir);
    }
    const r = await run('git', ['rev-parse', '--show-toplevel'], dir, s.timeoutMs);
    const root = r.code === 0 ? r.stdout.trim() || undefined : undefined;
    this.roots.set(dir, root);
    return root;
  }

  private async update(doc: vscode.TextDocument): Promise<void> {
    const s = settings();
    const key = doc.uri.toString();
    if (!s.enabled || doc.uri.scheme !== 'file') {
      this.markers.delete(key);
      this.redraw(doc);
      return;
    }
    const file = doc.uri.fsPath;
    const root = await this.repoRoot(path.dirname(file), s);
    if (!root) {
      this.markers.delete(key);
      this.redraw(doc);
      return;
    }
    const rel = normalizePath(path.relative(root, file));
    if (rel.startsWith('../') || path.isAbsolute(rel)) {
      return;
    }

    const whoRun = run(s.bin, ['who', '--json'], root, s.timeoutMs);
    const radarRun =
      s.radar && !this.radarMissing ? run(s.bin, ['radar', '--json', rel], root, s.timeoutMs) : undefined;

    let claims: Claim[] = [];
    const who = await whoRun;
    if (who.code === 0) {
      try {
        claims = parseWho(who.stdout);
      } catch (err) {
        this.output.appendLine(`yonk who --json: ${String(err)}`);
      }
    } else if (!this.whoFailedNoted) {
      this.whoFailedNoted = true;
      this.output.appendLine(
        `could not run "${s.bin} who --json" in ${root} (exit ${who.code}): ${who.stderr.trim()}. ` +
          'Install yonk or set "yonk.path".',
      );
    }

    let radar: RadarReport | undefined;
    if (radarRun) {
      const r = await radarRun;
      radar = radarFromRun(r.code, r.stdout);
      if (!radar && /unrecognized subcommand|unexpected argument/i.test(r.stderr)) {
        // An older yonk without radar: stop asking until settings change.
        this.radarMissing = true;
      } else if (!radar && r.stderr.trim()) {
        this.output.appendLine(`yonk radar --json ${rel}: ${r.stderr.trim()}`);
      }
      for (const w of radar?.warnings ?? []) {
        this.output.appendLine(`yonk radar: ${w}`);
      }
    }

    let spans: SymbolSpan[] = [];
    const needSpans = claims.some((c) => c.path === rel) || (radar?.hits.length ?? 0) > 0;
    if (needSpans) {
      try {
        spans = flattenSymbols(
          await vscode.commands.executeCommand<(vscode.DocumentSymbol | vscode.SymbolInformation)[]>(
            'vscode.executeDocumentSymbolProvider',
            doc.uri,
          ),
        );
      } catch {
        spans = [];
      }
    }
    const lines: string[] = [];
    for (let i = 0; i < doc.lineCount; i++) {
      lines.push(doc.lineAt(i).text);
    }
    const now = Math.floor(Date.now() / 1000);
    this.markers.set(key, markersFor(rel, claims, radar, spans, lines, now));
    this.redraw(doc);
  }

  /** Apply the stored markers to every visible editor of `doc`. */
  redraw(doc: vscode.TextDocument): void {
    for (const editor of vscode.window.visibleTextEditors) {
      if (editor.document.uri.toString() === doc.uri.toString()) {
        this.apply(editor);
      }
    }
  }

  apply(editor: vscode.TextEditor): void {
    const markers = this.markers.get(editor.document.uri.toString()) ?? [];
    const claimOpts: vscode.DecorationOptions[] = [];
    const radarOpts: vscode.DecorationOptions[] = [];
    const last = Math.max(0, editor.document.lineCount - 1);
    for (const [line, group] of groupByLine(markers)) {
      const l = Math.min(line, last);
      const hover = new vscode.MarkdownString();
      hover.appendMarkdown('**Yonk**\n\n');
      for (const m of group) {
        hover.appendMarkdown(`- ${m.kind === 'claim' ? 'Claim' : 'Radar'}: `);
        hover.appendText(m.text);
        hover.appendMarkdown('\n');
      }
      const opt: vscode.DecorationOptions = {
        range: new vscode.Range(l, 0, l, 0),
        hoverMessage: hover,
      };
      // A line with any radar hit gets the warning icon.
      (group.some((m) => m.kind === 'radar') ? radarOpts : claimOpts).push(opt);
    }
    editor.setDecorations(this.claimType, claimOpts);
    editor.setDecorations(this.radarType, radarOpts);
  }
}

export function activate(context: vscode.ExtensionContext): void {
  const deco = new YonkDecorator(context);
  context.subscriptions.push(deco);

  const refreshVisible = () => {
    const seen = new Set<string>();
    for (const e of vscode.window.visibleTextEditors) {
      const k = e.document.uri.toString();
      if (!seen.has(k)) {
        seen.add(k);
        void deco.refresh(e.document);
      }
    }
  };

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => void deco.refresh(doc)),
    vscode.workspace.onDidSaveTextDocument((doc) => void deco.refresh(doc)),
    vscode.window.onDidChangeVisibleTextEditors((editors) => {
      for (const e of editors) {
        deco.apply(e);
      }
    }),
    vscode.window.onDidChangeActiveTextEditor((e) => {
      if (e) {
        void deco.refresh(e.document);
      }
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration('yonk')) {
        deco.clearCaches();
        refreshVisible();
      }
    }),
    vscode.commands.registerCommand('yonk.refresh', () => {
      deco.clearCaches();
      refreshVisible();
    }),
  );
  refreshVisible();
}

export function deactivate(): void {
  // Disposables registered in activate() clean up.
}
