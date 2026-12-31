//! The real breaks and false alarms of `bench/main-breaks`, reduced to a few
//! lines each, so CI notices when a check loses one or brings one back. The
//! benchmark itself needs the network and never runs in CI. The code here is
//! written for these tests, with the shape of the real one, not copied.
//!
//! Each test links to the part of the benchmark's README that has its row, and
//! names the commit in the row's Repair column, as rows have no anchors. The
//! false alarms have no row there, only a note; their merges are in
//! `bench/main-breaks/data/judgements.toml`.
//!
//! # Real breaks without a test
//!
//! Marked not catchable in the README (named by their repair):
//!
//! - temporal `a1d8c7249`, `uuid.New`: only its return type changed.
//! - temporal `3e01afd89`, `UpdatedNodes`: a count changed at run time.
//! - temporal `280a03492`, `OverrideDynamicConfig`: the suite embeds another
//!   base type; the method still exists on the old one.
//! - opentelemetry-collector-contrib `488a12f31`, `tailSamplingSpanProcessor`:
//!   a factory returns another type.
//! - opentelemetry-collector-contrib `07a9611f4`, `TLSSetting`: the field was
//!   renamed in a dependency.
//! - opentelemetry-collector-contrib `765ed69d4`, `MaxSizeItems`: the field's
//!   type changed in a dependency.
//! - next.js `00161ce1a`, `chunk_groups`: a field's type lost a method that only
//!   the outside type has.
//! - next.js `596443802`, `zero_before_accessor`: the compiler emits other names.
//! - home-assistant/core `4aade14c9`, `growth_mode::state::standard`: a reference
//!   in a JSON file, in the project's own format.
//! - home-assistant/core `52da429fb`, `AbstractOAuth2Implementation`: a returned
//!   type became wider than a parameter's.
//!
//! Flagged, but tested elsewhere, as it needs a file over 1 MiB:
//!
//! - supabase `510475401`, `AnalyticsResponse`: `check_keys_ecma.rs`.
//!
//! Catchable, but the check is not on main yet:
//!
//! - vscode `9c5e7fa81`, `Codicon.extensionLarge` (bead yonk-z9wn5.20).
//!
//! No finding to expect: yonk leaves next.js `f92b159e5` (`Page`) and
//! home-assistant/core `cd7fe836b` (`MagicMock`) in conflict, and backstage
//! `394fa9f40` (`verifyRevocationClient`) could not be run.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file of the merge: its path, and its text as a diff of both sides. The
/// first column of a line says who has it:
///
/// - ` ` everyone
/// - `-` base, and the side with the use: the other side removes it
/// - `+` the side that breaks the use adds it
/// - `>` the side with the use adds it: the use itself
/// - `*` the side with the use adds it: the rest of its change
type File = (&'static str, &'static str);

/// The lines of `diff` whose first column is in `columns`.
fn lines_of(diff: &str, columns: &str) -> String {
    let mut text = String::new();
    for line in diff.lines().filter(|l| !l.is_empty()) {
        let column = line.chars().next().unwrap();
        assert!(" -+>*".contains(column), "no such column: {line:?}");
        if columns.contains(column) {
            text.push_str(&line[1..]);
            text.push('\n');
        }
    }
    text
}

/// What [`check_merge`] finds in git's merge of the files. `breaking` is the
/// side that breaks the use; `with_use` is false to leave the use out.
fn findings(files: &[File], breaking: MergeSide, with_use: bool) -> Vec<Finding> {
    let texts: Vec<[String; 4]> = files
        .iter()
        .map(|&(path, diff)| {
            let base = lines_of(diff, " -");
            let changed = lines_of(diff, " +");
            let using = lines_of(diff, if with_use { " ->*" } else { " -*" });
            let (ours, theirs) = match breaking {
                MergeSide::Ours => (changed, using),
                MergeSide::Theirs => (using, changed),
            };
            let merged = merge_lines(&base, &ours, &theirs, &Labels::default());
            assert!(merged.is_clean(), "{path} conflicts:\n{}", merged.text);
            let all = [base, ours, theirs, merged.text];
            // A text that doesn't parse gets no findings, which would prove nothing.
            if let Some(lang) = Language::from_path(Path::new(path)) {
                for text in &all {
                    let parsed = parse_entities(lang, text);
                    assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
                }
            }
            all
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&texts)
        .map(|(&(path, _), [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The merge is flagged with exactly these (path, symbol), all of `kind`, and
/// without the use nothing is found, whichever side is ours. `both-edited`
/// notes don't count as flagged: they don't fail the check.
#[track_caller]
fn assert_flagged(files: &[File], kind: FindingKind, want: &[(&str, &str)]) {
    for side in SIDES {
        let mut found = findings(files, side, true);
        found.retain(|f| f.kind != FindingKind::BothEdited);
        let got: Vec<(&str, &str)> = found
            .iter()
            .map(|f| (f.path.as_deref().unwrap_or_default(), f.symbol.as_str()))
            .collect();
        assert_eq!(got, want, "broken by {side:?}: {found:#?}");
        for f in &found {
            assert_eq!(f.kind, kind, "{f}");
            // A duplicate is of both sides' making.
            let blamed = (kind != FindingKind::DuplicateDefinition).then_some(side);
            assert_eq!(f.side, blamed, "{f}");
        }
        let without = findings(files, side, false);
        assert!(without.is_empty(), "without the use: {without:#?}");
    }
}

/// Nothing is found in the merge, whichever side is ours. With `real_use`, a
/// use of the member that was deleted, in place of the harmless one, it is
/// flagged: the silence is not because the deletion goes unseen.
#[track_caller]
fn assert_no_false_alarm(deletion: File, harmless: File, real_use: File, symbol: &str) {
    for side in SIDES {
        let found = findings(&[deletion, harmless], side, true);
        assert!(found.is_empty(), "deleted by {side:?}: {found:#?}");
    }
    let want = [(real_use.0, symbol)];
    assert_flagged(&[deletion, real_use], FindingKind::BrokenReference, &want);
}

// ------------------------------------------- the 6 breaks flagged in the run

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// temporal `baa033892`.
#[test]
fn temporal_register_namespace_gained_a_parameter() {
    let helper = (
        "tests/testcore/base.go",
        "
 package testcore
 
 type Base struct{ client Client }
 
-func (b *Base) RegisterNamespace(name string, days int, archive bool, from, to string) error {
+func (b *Base) RegisterNamespace(ctx Context, name string, days int, archive bool, from, to string) error {
 	return b.client.Register(name, days, archive, from, to)
 }
",
    );
    let test = (
        "tests/gethistory_test.go",
        "
 package tests
 
 func (s *HistorySuite) TestOne() {
 	s.Run()
 }
>
>func (s *HistorySuite) TestOther() {
>	s.NoError(s.RegisterNamespace(\"other\", 1, false, \"\", \"\"))
>	s.NoError(s.RegisterNamespace(\"third\", 1, false, \"\", \"\"))
>}
",
    );
    assert_flagged(
        &[helper, test],
        FindingKind::ArityMismatch,
        &[("tests/gethistory_test.go", "RegisterNamespace")],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// supabase `e73811f1c`.
#[test]
fn supabase_hook_file_deleted() {
    let hook = (
        "hooks/misc/useTrackExperimentExposure.ts",
        "
-import { useEffect } from 'react'
-
-export function useTrackExperimentExposure(name: string) {
-  useEffect(() => send(name), [name])
-}
",
    );
    let user = (
        "components/plan-presentation.ts",
        "
>import { useTrackExperimentExposure } from 'hooks/misc/useTrackExperimentExposure'
>
 export function usePlans() {
>  useTrackExperimentExposure('plans')
   return ['free', 'pro']
 }
",
    );
    let test = (
        "components/PlanPanel.test.tsx",
        "
 import { vi } from 'vitest'
 
>vi.mock('hooks/misc', () => ({ useTrackExperimentExposure: vi.fn() }))
>
 test('shows the plans', () => {
   render(<PlanPanel />)
 })
",
    );
    assert_flagged(
        &[hook, test, user],
        FindingKind::BrokenReference,
        &[
            ("components/PlanPanel.test.tsx", "useTrackExperimentExposure"),
            (
                "components/plan-presentation.ts",
                "useTrackExperimentExposure",
            ),
        ],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// next.js `2b2c8f2f7`.
#[test]
fn nextjs_generate_source_map_parameter_removed() {
    let file = (
        "src/browser_runtime.rs",
        "
 pub fn get_browser_runtime_code(
     context: Context,
-    generate_source_map: bool,
     base_path: &str,
 ) -> Code {
     let mut code = Code::new(context);
     code.push(base_path);
>    code.push(embed_worker(context, generate_source_map));
     code.build()
 }
",
    );
    assert_flagged(
        &[file],
        FindingKind::BrokenReference,
        &[("src/browser_runtime.rs", "generate_source_map")],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// home-assistant/core `9222c8f8f`. As in the row, the finding is the key taken
/// out of the `DeviceInfo` type, not the base class's new constructor
/// parameters.
#[test]
fn home_assistant_via_device_removed() {
    let info = (
        "homeassistant/helpers/device_registry.py",
        "
 class DeviceInfo(TypedDict, total=False):
     name: str
     model: str
-    via_device: tuple[str, str]
",
    );
    let switch = (
        "homeassistant/components/nobo_hub/switch.py",
        "
>from homeassistant.helpers.device_registry import DeviceInfo
>
>
>class NoboSwitch:
>    def __init__(self, hub):
>        self.info = DeviceInfo(name=\"Switch\", via_device=(\"nobo\", hub.serial))
",
    );
    assert_flagged(
        &[info, switch],
        FindingKind::BrokenReference,
        &[("homeassistant/components/nobo_hub/switch.py", "via_device")],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// vscode `490adb69a`.
#[test]
fn vscode_action_type_member_renamed() {
    let types = (
        "agentHost/common/actions.ts",
        "
 export const enum ActionType {
   SessionReady = 'session/ready',
-  SessionResponsePart = 'session/responsePart',
+  ChatResponsePart = 'chat/responsePart',
   SessionDone = 'session/done',
 }
",
    );
    let session = (
        "agentHost/node/copilotAgentSession.ts",
        "
 import { ActionType } from '../common/actions';
 
 export class CopilotAgentSession {
   start() {
     this.emit({ type: ActionType.SessionReady });
   }
>
>  resume(part: string) {
>    this.emit({ type: ActionType.SessionResponsePart, part });
>  }
 }
",
    );
    assert_flagged(
        &[types, session],
        FindingKind::BrokenReference,
        &[(
            "agentHost/node/copilotAgentSession.ts",
            "SessionResponsePart",
        )],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// vscode `b0008540d`.
#[test]
fn vscode_group_model_field_removed() {
    let file = (
        "sessions/browser/copilotChatSessionsProvider.ts",
        "
 export class SessionsProvider {
   private readonly _cache = new Map<string, Session>();
-  private readonly _groupModel = new GroupModel();
 
   get(id: string) {
     return this._cache.get(id);
   }
 
   clear() {
     this._cache.clear();
   }
>
>  remove(id: string) {
>    this._groupModel.remove(id);
>  }
 }
",
    );
    assert_flagged(
        &[file],
        FindingKind::BrokenReference,
        &[(
            "sessions/browser/copilotChatSessionsProvider.ts",
            "_groupModel",
        )],
    );
}

// ------------------------------ missed in the run, flagged by a later check

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// temporal `899a0fbdb` (bead yonk-z9wn5.14).
#[test]
fn temporal_err_declared_twice() {
    let file = (
        "chasm/lib/callback/executors_test.go",
        "
 package callback
 
 func TestInvoke(t *testing.T) {
 	registry := newRegistry()
+	err := registry.Register(library)
+	require.NoError(t, err)
 	clock := newClock()
 	clock.Start()
>	err := loadNamespace(clock)
>	require.NoError(t, err)
 	run(registry, clock)
 }
",
    );
    assert_flagged(
        &[file],
        FindingKind::DuplicateDefinition,
        &[("chasm/lib/callback/executors_test.go", "err")],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// opentelemetry-collector-contrib `dbb4bd456` (bead yonk-z9wn5.16): the
/// changelog entry that names the old function must not hide the break.
#[test]
fn opentelemetry_factory_renamed_with_a_changelog() {
    let factory = (
        "pkg/ottl/ottlfuncs/func_is_root_span.go",
        "
 package ottlfuncs
 
-func NewIsRootSpanFactoryNew() Factory {
+func NewIsRootSpanFactory() Factory {
 	return newFactory(\"IsRootSpan\")
 }
",
    );
    let test = (
        "pkg/ottl/ottlfuncs/func_is_root_span_test.go",
        "
 package ottlfuncs
 
 func helper() {}
>
>func TestIsRootSpan(t *testing.T) {
>	check(t, NewIsRootSpanFactoryNew())
>}
",
    );
    let changelog = (
        ".chloggen/rename-factory.yaml",
        "
+change_type: breaking
+component: pkg/ottl
+note: Rename `NewIsRootSpanFactoryNew` to `NewIsRootSpanFactory`.
",
    );
    assert_flagged(
        &[changelog, factory, test],
        FindingKind::BrokenReference,
        &[(
            "pkg/ottl/ottlfuncs/func_is_root_span_test.go",
            "NewIsRootSpanFactoryNew",
        )],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// opentelemetry-collector-contrib `2ea82d958` (bead yonk-z9wn5.17).
#[test]
fn opentelemetry_embedded_mutex_removed() {
    let types = (
        "processor/sampling/types.go",
        "
 package sampling
 
-import \"sync\"
-
 type TraceData struct {
-	sync.Mutex
 	SpanCount int
 }
",
    );
    let limiter = (
        "processor/sampling/bytes_limiting.go",
        "
>package sampling
>
>func evaluate(trace *TraceData) int {
>	trace.Lock()
>	defer trace.Unlock()
>	return trace.SpanCount
>}
",
    );
    assert_flagged(
        &[types, limiter],
        FindingKind::BrokenReference,
        &[("processor/sampling/bytes_limiting.go", "TraceData.Lock")],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// next.js `6ebc729c8` (bead yonk-z9wn5.18). The check names the variant; the
/// message names the field.
#[test]
fn nextjs_enum_variant_gained_a_field() {
    let rows = (
        "crates/trace/src/tracing.rs",
        "
 pub enum TraceRow {
     Start { ts: u64 },
     MemorySample {
         ts: u64,
         memory: u64,
+        active_worker_threads: u32,
     },
 }
",
    );
    let size = (
        "crates/trace-size/src/lib.rs",
        "
>use trace::tracing::TraceRow;
>
>fn sample() -> TraceRow {
>    TraceRow::MemorySample { ts: 1, memory: 2 }
>}
",
    );
    assert_flagged(
        &[rows, size],
        FindingKind::MissingField,
        &[("crates/trace-size/src/lib.rs", "TraceRow::MemorySample")],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// next.js `2293d650f` (bead yonk-z9wn5.19).
#[test]
fn nextjs_function_became_async() {
    let function = (
        "src/cache-busting.ts",
        "
-export function computeCacheBustingSearchParam(header: string): string {
-  return hash(header)
+export async function computeCacheBustingSearchParam(header: string): Promise<string> {
+  return await digest(header)
 }
",
    );
    let test = (
        "test/cache-components.test.ts",
        "
 import { computeCacheBustingSearchParam } from '../src/cache-busting'
 
 function helper() {}
>
>async function request() {
>  const url = new URL('/static', 'http://localhost')
>  const param = computeCacheBustingSearchParam('1')
>  if (param) {
>    url.searchParams.set('_rsc', param)
>  }
>  return fetch(url)
>}
",
    );
    assert_flagged(
        &[function, test],
        FindingKind::ArityMismatch,
        &[(
            "test/cache-components.test.ts",
            "computeCacheBustingSearchParam",
        )],
    );
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#every-real-break>:
/// vscode `2f157094c` (bead yonk-z9wn5.21).
#[test]
fn vscode_object_key_added_twice() {
    let file = (
        "agentHost/node/copilotAgent.ts",
        "
 export function start(client: Client) {
   return client.createSession({
     model: 'a',
+    enableConfigDiscovery: true,
     streaming: true,
     tools: [],
>    enableConfigDiscovery: true,
     hooks: {},
   });
 }
",
    );
    assert_flagged(
        &[file],
        FindingKind::DuplicateDefinition,
        &[("agentHost/node/copilotAgent.ts", "enableConfigDiscovery")],
    );
}

// ------------------------------------- the 3 false alarms (yonk-z9wn5.22)

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#how-to-read-the-numbers>:
/// `fmt.Errorf`: opentelemetry-collector-contrib merge `ab8022a4b`.
#[test]
fn opentelemetry_fmt_errorf_is_no_false_alarm() {
    let double = (
        "receiver/double_test.go",
        "
 package receiver
 
 type double struct{}
-
-func (d *double) Errorf(format string, args ...any) {}
",
    );
    let harmless = (
        "translator/faro/faro_to_logs.go",
        "
 package faro
 
 import \"fmt\"
 
 func first() error { return fmt.Errorf(\"first\") }
>
>func second() error { return fmt.Errorf(\"second\") }
",
    );
    let real_use = (
        "receiver/user_test.go",
        "
 package receiver
 
 func first() {}
>
>func second(d *double) { d.Errorf(\"second\") }
",
    );
    assert_no_false_alarm(double, harmless, real_use, "Errorf");
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#how-to-read-the-numbers>:
/// `t.Logf`: kubernetes merge `aad87f2ee`.
#[test]
fn kubernetes_t_logf_is_no_false_alarm() {
    let sink = (
        "pkg/log/sink.go",
        "
 package log
 
 type Sink struct {
 	Name string
-	Logf func(format string, args ...any)
 }
",
    );
    let harmless = (
        "pkg/validation/match.go",
        "
 package validation
 
 import \"testing\"
 
 func first(t *testing.T) {}
>
>func second(t *testing.T) { t.Logf(\"second\") }
",
    );
    let real_use = (
        "pkg/log/user.go",
        "
 package log
 
 func first() {}
>
>func second(s *Sink) { s.Logf(\"second\") }
",
    );
    assert_no_false_alarm(sink, harmless, real_use, "Logf");
}

/// <https://github.com/kaiserarg/yonk/blob/main/bench/main-breaks/README.md#how-to-read-the-numbers>:
/// a local `saved`: vscode merge `7d32bacb9`.
#[test]
fn vscode_local_saved_is_no_false_alarm() {
    let script = (
        "build/cache.ts",
        "
 export class Cache {
   size = 1;
-  saved = 0;
 }
",
    );
    let harmless = (
        "inbox/notifications.ts",
        "
 export function first() {}
>
>export function second(store: Store) {
>  const saved = store.load();
>  return saved ? parse(saved) : undefined;
>}
",
    );
    let real_use = (
        "build/report.ts",
        "
 export function first() {}
>
>export function second(cache: Cache) {
>  return cache.saved;
>}
",
    );
    assert_no_false_alarm(script, harmless, real_use, "saved");
}
