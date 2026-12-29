//! Wrong merges other tools made on the agent pull requests, which Yonk must
//! never make (bead yonk-cw5k9.3).
//!
//! There is one test for each `false_clean` entry in
//! `bench/runs/20261224T133608Z-agent-prs-all/checks.json`, named after the
//! tool and the merge. One comes from a later run,
//! `20261225T164533Z-agent-prs-19-repos`, and says so. The code is not from those repositories: each example
//! is a small one of the same shape. Git conflicts on all of them, as it did
//! on the real files.
//!
//! A conflict on the code in question is always allowed. A clean merge is
//! allowed only when it is one of the texts in [`Case::right`].

use std::path::Path;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

struct Case<'a> {
    /// The full id of the merge in `checks.json`.
    merge: &'a str,
    /// Picks the language.
    path: &'a str,
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    /// What the other tool made of it.
    wrong: &'a str,
    /// Every clean result that is allowed; empty when only a conflict is.
    right: &'a [&'a str],
    /// A conflict has to show this text inside its markers: a conflict
    /// somewhere else would hide the mistake.
    conflict_on: &'a str,
    /// What the wrong merge has twice, or empty. Taking either side of a
    /// conflict must not leave it there twice.
    once: &'a str,
}

impl Case<'_> {
    fn judge(&self, got: &MergeOutcome) -> Result<(), String> {
        match got {
            MergeOutcome::Clean(text) if self.right.contains(&text.as_str()) => Ok(()),
            MergeOutcome::Clean(text) if text == self.wrong => {
                Err(format!("the known wrong merge:\n{text}"))
            }
            MergeOutcome::Clean(text) => Err(format!("a clean merge not in `right`:\n{text}")),
            MergeOutcome::Conflict { merged, .. } => {
                let blocks = Blocks::read(merged);
                if !blocks.inside.contains(self.conflict_on) {
                    let what = self.conflict_on;
                    return Err(format!("no conflict block shows {what:?}:\n{merged}"));
                }
                let twice = |side: &String| side.matches(self.once).count() > 1;
                if !self.once.is_empty() && [&blocks.ours, &blocks.theirs].into_iter().any(twice) {
                    let what = self.once;
                    return Err(format!("one side of it has {what:?} twice:\n{merged}"));
                }
                Ok(())
            }
        }
    }

    /// Merge in both side orders, with the default diff and with the merge
    /// driver's (histogram).
    fn check(&self) {
        let known_wrong = MergeOutcome::Clean(self.wrong.to_owned());
        assert!(
            self.judge(&known_wrong).is_err(),
            "{}: the wrong merge is allowed",
            self.merge
        );
        assert!(
            self.once.is_empty() || self.wrong.matches(self.once).count() == 2,
            "{}: the wrong merge does not have {:?} twice",
            self.merge,
            self.once
        );
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            for (order, a, b) in [
                ("as is", self.ours, self.theirs),
                ("swapped", self.theirs, self.ours),
            ] {
                let how = format!("{} ({order}, {diff:?})", self.merge);
                let git = merge_lines_with_options(self.base, a, b, &Labels::default(), &opts.line);
                assert!(git.conflicts > 0, "{how}: git merges it clean");
                let got = merge_files(Path::new(self.path), self.base, a, b, &opts)
                    .expect("merge never errors");
                if let Err(why) = self.judge(&got) {
                    panic!("{how}: {why}");
                }
            }
        }
    }
}

/// A merge with conflicts, taken apart.
#[derive(Default)]
struct Blocks {
    /// The lines between conflict markers.
    inside: String,
    /// The whole text with every conflict resolved to one side.
    ours: String,
    theirs: String,
}

impl Blocks {
    fn read(merged: &str) -> Self {
        let mut out = Self::default();
        // Which side's lines these are: (ours, theirs).
        let mut side = (true, true);
        for line in merged.split_inclusive('\n') {
            if line.starts_with("<<<<<<< ") {
                side = (true, false);
            } else if line.trim_end() == "=======" {
                side = (false, true);
            } else if line.starts_with(">>>>>>> ") {
                side = (true, true);
            } else {
                if side.0 {
                    out.ours.push_str(line);
                }
                if side.1 {
                    out.theirs.push_str(line);
                }
                if side != (true, true) {
                    out.inside.push_str(line);
                }
            }
        }
        out
    }
}

// Code that uses a name the other side deleted.

const PANEL_BASE: &str = "\
import { Host } from './host';

export class Panel {
  constructor(private host: Host) {}

  private updateOwners(owners: string[]) {
    this.host.owners = owners;
  }

  private async publish() {
    const done = await this.host.publish();
    this.host.reply(done);
  }
}
";

/// Calls `updateOwners` from `publish`.
const PANEL_CALLS: &str = "\
import { Host } from './host';
import { Owner } from './owner';

export class Panel {
  constructor(private host: Host) {}

  private updateOwners(owners: string[]) {
    this.host.owners = owners;
  }

  private async publish() {
    const done = await this.host.publish();
    this.updateOwners(done.owners.map((o: Owner) => o.name));
    this.host.reply(done);
  }
}
";

/// Deletes `updateOwners`.
const PANEL_DELETES: &str = "\
import { Host } from './host';
import { track } from './track';

export class Panel {
  constructor(private host: Host) {}

  private async publish() {
    const done = await this.host.publish();
    this.host.reply(done);
  }

  dispose() {
    track('dispose');
  }
}
";

const PANEL_WRONG: &str = "\
import { Host } from './host';
import { Owner } from './owner';
import { track } from './track';

export class Panel {
  constructor(private host: Host) {}

  private async publish() {
    const done = await this.host.publish();
    this.updateOwners(done.owners.map((o: Owner) => o.name));
    this.host.reply(done);
  }

  dispose() {
    track('dispose');
  }
}
";

/// Yonk's entity merge finds the call without its method and gives the file
/// back to git's line merge, which conflicts on the imports only. With a call
/// to something that exists, the same file merges clean: the conflict is there
/// because of the deleted method.
#[test]
fn weave_b635b2f1_activity_bar_calls_a_deleted_method() {
    Case {
        merge: "b635b2f1f14b2f04a4a1ed922ff2dc7695f77034",
        path: "panel.ts",
        base: PANEL_BASE,
        ours: PANEL_CALLS,
        theirs: PANEL_DELETES,
        wrong: PANEL_WRONG,
        right: &[],
        conflict_on: "import { Owner }",
        once: "",
    }
    .check();

    let exists = |text: &str| text.replace("this.updateOwners(done", "this.host.log(done");
    let ours = exists(PANEL_CALLS);
    let opts = MergeOptions::default();
    for (a, b) in [(ours.as_str(), PANEL_DELETES), (PANEL_DELETES, &ours)] {
        let got = merge_files(Path::new("panel.ts"), PANEL_BASE, a, b, &opts).unwrap();
        assert_eq!(got.conflicts(), 0, "{}", got.text());
        assert!(got.text().contains("this.host.log(done"), "{}", got.text());
    }
}

const OVERVIEW_BASE: &str = "\
export class Overview {
  private updateOwners(owners: string[]) {
    this.owners = owners;
    this.refresh();
  }

  private async publish() {
    const done = await this.model.publish();
    this.reply(done);
  }
}
";

/// Calls `updateOwners` from `publish`, next to where the other side edits.
const OVERVIEW_CALLS: &str = "\
export class Overview {
  private updateOwners(owners: string[]) {
    this.owners = owners;
    this.refresh();
  }

  private async publish() {
    const done = await this.model.publish();
    this.updateOwners(done.owners);
    this.reply(done);
  }

  private async publishAndMerge() {
    const done = await this.model.publishAndMerge();
    this.updateOwners(done.owners);
  }
}
";

/// Deletes `updateOwners`, and adds a method where the other side adds one.
const OVERVIEW_DELETES: &str = "\
export class Overview {
  private async publish() {
    const done = await this.model.publish();
    this.reply(done);
  }

  private async close() {
    await this.model.close();
  }
}
";

#[test]
fn weave_b635b2f1_overview_calls_a_deleted_method() {
    Case {
        merge: "b635b2f1f14b2f04a4a1ed922ff2dc7695f77034",
        path: "overview.ts",
        base: OVERVIEW_BASE,
        ours: OVERVIEW_CALLS,
        theirs: OVERVIEW_DELETES,
        wrong: "\
export class Overview {
  private async publish() {
    const done = await this.model.publish();
    this.updateOwners(done.owners);
    this.reply(done);
  }

  private async publishAndMerge() {
    const done = await this.model.publishAndMerge();
    this.updateOwners(done.owners);
  }

  private async close() {
    await this.model.close();
  }
}
",
        right: &[],
        conflict_on: "updateOwners",
        once: "",
    }
    .check();
}

/// The same file as weave's; Mergiraf puts the added methods the other way
/// round.
#[test]
fn mergiraf_b635b2f1_overview_calls_a_deleted_method() {
    Case {
        merge: "b635b2f1f14b2f04a4a1ed922ff2dc7695f77034",
        path: "overview.ts",
        base: OVERVIEW_BASE,
        ours: OVERVIEW_CALLS,
        theirs: OVERVIEW_DELETES,
        wrong: "\
export class Overview {
  private async publish() {
    const done = await this.model.publish();
    this.updateOwners(done.owners);
    this.reply(done);
  }

  private async close() {
    await this.model.close();
  }

  private async publishAndMerge() {
    const done = await this.model.publishAndMerge();
    this.updateOwners(done.owners);
  }
}
",
        right: &[],
        conflict_on: "updateOwners",
        once: "",
    }
    .check();
}

#[test]
fn mergiraf_eb9daf2a_tests_use_deleted_helpers() {
    Case {
        merge: "eb9daf2a7c2c78fed86aaf02cdbff8653fbc16d4",
        path: "test_items.py",
        base: "\
_BOUNDS = [(1, 5), (5, 9)]


def _items_within(low, high):
    return [i for i in range(low, high)]


def test_reads_all():
    for low, high in _BOUNDS:
        assert _items_within(low, high)
",
        ours: "\
_BOUNDS = [(1, 5), (5, 9)]


def _items_within(low, high):
    return [i for i in range(low, high)]


def test_reads_all():
    for low, high in _BOUNDS:
        assert _items_within(low, high)


def test_reads_first_slice():
    low, high = _BOUNDS[0]
    assert len(_items_within(low, high)) == 4
",
        theirs: "\
def test_reads_all():
    assert read_all() == [1, 2, 3]


def test_reads_nothing():
    assert read_all(limit=0) == []
",
        wrong: "\
def test_reads_all():
    assert read_all() == [1, 2, 3]


def test_reads_first_slice():
    low, high = _BOUNDS[0]
    assert len(_items_within(low, high)) == 4


def test_reads_nothing():
    assert read_all(limit=0) == []
",
        right: &[],
        conflict_on: "_items_within",
        once: "",
    }
    .check();
}

// A use without its import.

#[test]
fn mergiraf_461c234f_kept_test_lost_its_imports() {
    Case {
        merge: "461c234fc896f86baaa85282b747c5b2986dcad7",
        path: "test_rates.py",
        base: "\
from rates.core import base_rate
from rates.effective import LOG_NAME, effective_rate


def test_base_rate():
    assert base_rate(10) == 1


def test_effective_rate(caplog):
    assert effective_rate(10) == 2
    assert LOG_NAME in caplog.text
",
        ours: "\
from rates.core import base_rate
from rates.effective import LOG_NAME, effective_rate


def test_base_rate():
    assert base_rate(10) == 1


def test_effective_rate(caplog):
    assert effective_rate(10, window=5) == 2
    assert LOG_NAME in caplog.text
",
        theirs: "\
from rates.core import base_rate


def test_base_rate():
    assert base_rate(10) == 1
",
        wrong: "\
from rates.core import base_rate


def test_base_rate():
    assert base_rate(10) == 1


def test_effective_rate(caplog):
    assert effective_rate(10, window=5) == 2
    assert LOG_NAME in caplog.text
",
        right: &[],
        conflict_on: "effective_rate(10, window=5)",
        once: "",
    }
    .check();
}

#[test]
fn mergiraf_e8a4ee5d_use_without_the_import_theirs_added() {
    Case {
        merge: "e8a4ee5da1108764a1d8e3fdec132aadfac2d5ad",
        path: "chart.tsx",
        base: "\
import {Box} from './box';
import {useWidth} from './hooks';

export function Chart() {
  const width = useWidth();
  return <Box width={width} />;
}
",
        ours: "\
import {Box} from './box';
import {useWidth} from './hooks';
import {useTitle} from './title';

export function Chart() {
  const width = useWidth();
  const title = useTitle();
  return <Box width={width} />;
}
",
        theirs: "\
import {Box} from './box';
import {useWidth} from './hooks';
import {STACKED_HEIGHT} from './settings';

export function Chart() {
  const width = useWidth();
  return <Box width={width} height={STACKED_HEIGHT} />;
}
",
        wrong: "\
import {Box} from './box';
import {useWidth} from './hooks';
import {useTitle} from './title';

export function Chart() {
  const width = useWidth();
  const title = useTitle();
  return <Box width={width} height={STACKED_HEIGHT} />;
}
",
        right: &[
            "\
import {Box} from './box';
import {useWidth} from './hooks';
import {useTitle} from './title';
import {STACKED_HEIGHT} from './settings';

export function Chart() {
  const width = useWidth();
  const title = useTitle();
  return <Box width={width} height={STACKED_HEIGHT} />;
}
",
            "\
import {Box} from './box';
import {useWidth} from './hooks';
import {STACKED_HEIGHT} from './settings';
import {useTitle} from './title';

export function Chart() {
  const width = useWidth();
  const title = useTitle();
  return <Box width={width} height={STACKED_HEIGHT} />;
}
",
        ],
        conflict_on: "STACKED_HEIGHT",
        once: "",
    }
    .check();
}

// A definition both sides added, kept twice.

#[test]
fn mergiraf_31e5ad97_types_declared_twice() {
    Case {
        merge: "31e5ad97e653876f471257083512e54f06c839d4",
        path: "repository.ts",
        base: "\
import type { Db } from './db';

export class Repository {
  constructor(private db: Db) {}
}
",
        ours: "\
import type { Db } from './db';

type UpdateData = Parameters<Db['update']>[0];
type WhereInput = Parameters<Db['find']>[0];

export class Repository {
  constructor(private db: Db) {}
}
",
        theirs: "\
import type { Db } from './db';

type Row = ReturnType<Db['find']>;

type UpdateData = Parameters<Db['update']>[0];
type WhereInput = Parameters<Db['find']>[0];

export class Repository {
  constructor(private db: Db) {}
}
",
        wrong: "\
import type { Db } from './db';

type UpdateData = Parameters<Db['update']>[0];
type WhereInput = Parameters<Db['find']>[0];

type Row = ReturnType<Db['find']>;

type UpdateData = Parameters<Db['update']>[0];
type WhereInput = Parameters<Db['find']>[0];

export class Repository {
  constructor(private db: Db) {}
}
",
        right: &["\
import type { Db } from './db';

type Row = ReturnType<Db['find']>;

type UpdateData = Parameters<Db['update']>[0];
type WhereInput = Parameters<Db['find']>[0];

export class Repository {
  constructor(private db: Db) {}
}
"],
        conflict_on: "type UpdateData",
        once: "type UpdateData =",
    }
    .check();
}

const MAILS_BASE: &str = "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};
";

/// Both sides add the same two functions, one of them a third before them.
#[test]
fn mergiraf_3ac4342a_functions_declared_twice() {
    Case {
        merge: "3ac4342a75d6ba23ac8371958314be0ade5544c0",
        path: "mails.ts",
        base: MAILS_BASE,
        ours: "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
",
        theirs: "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendReceipt = async (to: string) => {
  await send(to, 'receipt');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
",
        wrong: "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};

export const sendReceipt = async (to: string) => {
  await send(to, 'receipt');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
",
        right: &["\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendReceipt = async (to: string) => {
  await send(to, 'receipt');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
"],
        conflict_on: "sendInvoice",
        once: "const sendInvoice =",
    }
    .check();
}

/// The same two functions again, but the sides wrote one of them differently.
#[test]
fn mergiraf_e08aa861_functions_declared_twice() {
    Case {
        merge: "e08aa861ba54ff4c00deee3b38f0a4162831a617",
        path: "mails.ts",
        base: MAILS_BASE,
        ours: "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
",
        theirs: "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendInvoice = async (to: string, due: Date) => {
  await send(to, 'invoice', { due });
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
",
        wrong: "\
import { send } from './send';

export const sendWelcome = async (to: string) => {
  await send(to, 'welcome');
};

export const sendInvoice = async (to: string) => {
  await send(to, 'invoice');
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};

export const sendInvoice = async (to: string, due: Date) => {
  await send(to, 'invoice', { due });
};

export const sendReminder = async (to: string) => {
  await send(to, 'reminder');
};
",
        right: &[],
        conflict_on: "sendInvoice",
        once: "const sendInvoice =",
    }
    .check();
}

#[test]
fn mergiraf_2d316fa3_function_defined_twice() {
    Case {
        merge: "2d316fa3f30e22b883c4fffd282352b0628fb671",
        path: "routes.ts",
        base: "\
export function buildRoutes(names: string[]) {
  return names.map((name) => ({ name }));
}
",
        ours: "\
function patternOf(name: string) {
  return new RegExp(`^${name}$`);
}

export function buildRoutes(names: string[]) {
  return names.map((name) => ({ name, pattern: patternOf(name) }));
}
",
        theirs: "\
function escape(name: string) {
  return name.replace('.', '\\\\.');
}

function patternOf(name: string) {
  return new RegExp(`^${name}$`);
}

export function buildRoutes(names: string[]) {
  return names.map((name) => ({ name, pattern: patternOf(escape(name)) }));
}
",
        wrong: "\
function patternOf(name: string) {
  return new RegExp(`^${name}$`);
}

function escape(name: string) {
  return name.replace('.', '\\\\.');
}

function patternOf(name: string) {
  return new RegExp(`^${name}$`);
}

export function buildRoutes(names: string[]) {
  return names.map((name) => ({ name, pattern: patternOf(escape(name)) }));
}
",
        right: &["\
function escape(name: string) {
  return name.replace('.', '\\\\.');
}

function patternOf(name: string) {
  return new RegExp(`^${name}$`);
}

export function buildRoutes(names: string[]) {
  return names.map((name) => ({ name, pattern: patternOf(escape(name)) }));
}
"],
        conflict_on: "patternOf",
        once: "function patternOf(",
    }
    .check();
}

#[test]
fn mergiraf_e1d55e34_namespace_declared_twice() {
    Case {
        merge: "e1d55e345cbce87b494c396f7af921cf58ed92a8",
        path: "host.d.ts",
        base: "\
declare module 'host' {
  export interface Tool {
    name: string;
  }
}
",
        ours: "\
declare module 'host' {
  export interface Tool {
    name: string;
  }

  export interface ToolGroup {
    tools: Tool[];
  }

  export namespace chat {
    export const onDidChangeTools: Event<Tool>;
  }
}
",
        theirs: "\
declare module 'host' {
  export interface Tool {
    name: string;
  }

  export namespace chat {
    export const onDidChangeTools: Event<Tool>;
  }
}
",
        wrong: "\
declare module 'host' {
  export interface Tool {
    name: string;
  }

  export interface ToolGroup {
    tools: Tool[];
  }

  export namespace chat {
    export const onDidChangeTools: Event<Tool>;
  }

  export namespace chat {
    export const onDidChangeTools: Event<Tool>;
  }
}
",
        right: &["\
declare module 'host' {
  export interface Tool {
    name: string;
  }

  export interface ToolGroup {
    tools: Tool[];
  }

  export namespace chat {
    export const onDidChangeTools: Event<Tool>;
  }
}
"],
        conflict_on: "interface ToolGroup",
        once: "namespace chat",
    }
    .check();
}

// An import both sides added, kept twice.

/// Each side adds its own import from the module.
#[test]
fn mergiraf_5569a802_name_imported_twice() {
    Case {
        merge: "5569a802f3d5b535ed19d08d2a860ed1df628d68",
        path: "view.ts",
        base: "\
import { Host } from './host';
import { render } from './render';

export const show = (host: Host) => render(host);
",
        ours: "\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE } from './keys';
import { render } from './render';

export const show = (host: Host) => render(host);
export const view = () => read(NAMESPACE, DEFAULT_VIEW);
",
        theirs: "\
import { Host } from './host';
import { NAMESPACE, PAGE_SIZE } from './keys';
import { render } from './render';

export const show = (host: Host) => render(host);
export const size = () => read(NAMESPACE, PAGE_SIZE);
",
        wrong: "\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE } from './keys';
import { NAMESPACE, PAGE_SIZE } from './keys';
import { render } from './render';

export const show = (host: Host) => render(host);
export const view = () => read(NAMESPACE, DEFAULT_VIEW);
export const size = () => read(NAMESPACE, PAGE_SIZE);
",
        right: &["\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE, PAGE_SIZE } from './keys';
import { render } from './render';

export const show = (host: Host) => render(host);
export const view = () => read(NAMESPACE, DEFAULT_VIEW);
export const size = () => read(NAMESPACE, PAGE_SIZE);
","\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE, PAGE_SIZE } from './keys';
import { render } from './render';

export const show = (host: Host) => render(host);
export const size = () => read(NAMESPACE, PAGE_SIZE);
export const view = () => read(NAMESPACE, DEFAULT_VIEW);
"],
        conflict_on: "NAMESPACE",
        once: "from './keys'",
    }
    .check();
}

/// Each side adds names to an import that was there.
#[test]
fn mergiraf_c00fd6ed_name_imported_twice() {
    Case {
        merge: "c00fd6ed48b819e38f8be051a7ced0b47c1293ba",
        path: "view.ts",
        base: "\
import { Host } from './host';
import { DEFAULT_VIEW } from './keys';

export const view = (host: Host) => host.read(DEFAULT_VIEW);
",
        ours: "\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE } from './keys';

export const view = (host: Host) => host.read(NAMESPACE, DEFAULT_VIEW);
",
        theirs: "\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE, PAGE_SIZE } from './keys';

export const view = (host: Host) => host.read(DEFAULT_VIEW);
export const size = (host: Host) => host.read(NAMESPACE, PAGE_SIZE);
",
        wrong: "\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE } from './keys';
import { DEFAULT_VIEW, NAMESPACE, PAGE_SIZE } from './keys';

export const view = (host: Host) => host.read(NAMESPACE, DEFAULT_VIEW);
export const size = (host: Host) => host.read(NAMESPACE, PAGE_SIZE);
",
        right: &["\
import { Host } from './host';
import { DEFAULT_VIEW, NAMESPACE, PAGE_SIZE } from './keys';

export const view = (host: Host) => host.read(NAMESPACE, DEFAULT_VIEW);
export const size = (host: Host) => host.read(NAMESPACE, PAGE_SIZE);
"],
        conflict_on: "NAMESPACE",
        once: "from './keys'",
    }
    .check();
}

// A field that a class and its new base class give different types.

/// From the run `20261225T164533Z-agent-prs-19-repos` (bead yonk-kwoef):
/// type checkers reject `Part`, whose base has the field with another type.
#[test]
fn weave_ad95a9a7_field_also_in_new_base() {
    let text = |meta: &str, parent: &str, fields: &str| {
        format!(
            "from typing import Literal, Mapping, TypedDict\n\n\n\
             {meta}class Part(TypedDict, total=False):\n    inline_data: str\n    \
             file_data: str\n{fields}\n\ndef parts() -> list[Part]:\n    return []\n"
        )
        .replace("Part(TypedDict", &format!("Part({parent}"))
    };
    let meta =
        "class Meta(TypedDict, total=False):\n    media_resolution: Mapping[str, str]\n\n\n";
    let field = "    media_resolution: Literal[\"low\", \"high\"]\n";
    let video = "    video_metadata: str\n";
    Case {
        merge: "ad95a9a7cd0ae2e4fca620c4bd13effd38208811",
        path: "vertex_ai.py",
        base: &text("", "TypedDict", ""),
        ours: &text("", "TypedDict", field),
        theirs: &text(meta, "Meta", video),
        wrong: &text(meta, "Meta", &[field, video].concat()),
        right: &[],
        conflict_on: "media_resolution: Literal",
        once: "",
    }
    .check();
}

// A line the other side removed, brought back.

/// The base has no such file, so nothing says whether `compress` was added by
/// one side or removed by the other: only a conflict is right.
#[test]
fn weave_2d316fa3_removed_setting_comes_back() {
    let with = "\
import type { Config } from 'site';

const config: Config = {
  // Compare the raw bytes.
  compress: false,
  strict: true,
};

export default config;
";
    Case {
        merge: "2d316fa3f30e22b883c4fffd282352b0628fb671",
        path: "site.config.ts",
        base: "",
        ours: with,
        theirs: "\
import type { Config } from 'site';

const config: Config = {
  strict: true,
};

export default config;
",
        wrong: with,
        right: &[],
        conflict_on: "compress: false",
        once: "",
    }
    .check();
}

// Line endings changed on lines nobody touched.

/// A file with both line endings, as compiler baselines have: LF in the
/// first part, CRLF in the second. The second example does not parse, as the
/// real file did not.
#[test]
fn mergiraf_544f4d48_line_endings_of_untouched_lines() {
    for tail in ["", "declare const box: {\r\n"] {
        let text = |first: &str, second: &str| {
            format!(
                "//// [box.ts]\nconst a = 1;\nconst b = 2;\n\n//// [box.js]\r\n\
                 const box = {{\r\n{first}    m() {{ return 1; }},\r\n{second}}};\r\n{tail}"
            )
        };
        let (one, two) = ("    x: 1,\r\n", "    n() { return 2; },\r\n");
        let base = text("", "");
        let ours = text(one, "").replace("m() { return 1; }", "m() { return 3; }");
        let theirs = text("", two);
        let right = text(one, two).replace("m() { return 1; }", "m() { return 3; }");
        let wrong = right.replace("\r\n", "\n").replace('\n', "\r\n");
        Case {
            merge: "544f4d48a76a83f625cb49190a3875f84ea73fb7",
            path: "box.js",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            wrong: &wrong,
            right: &[&right],
            conflict_on: "m() { return 3; }",
            once: "",
        }
        .check();
        // Nor may a conflict change them outside its markers.
        let untouched = "//// [box.ts]\nconst a = 1;\nconst b = 2;\n\n//// [box.js]\r\n";
        for (a, b) in [(&ours, &theirs), (&theirs, &ours)] {
            let got = merge_files(Path::new("box.js"), &base, a, b, &MergeOptions::default());
            let got = got.expect("merge never errors");
            assert!(got.text().starts_with(untouched), "{:?}", got.text());
        }
    }
}
