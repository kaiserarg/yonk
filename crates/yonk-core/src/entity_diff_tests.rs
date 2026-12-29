//! Tests for `entity_diff` (bead yonk-5ns.2): one fixture pair per MVP
//! language covering add, delete, modify, rename and signature change.

use super::*;

/// `(change, name, from, signature, export, visibility)` of every delta.
type Row = (DeltaKind, String, Option<String>, bool, bool, bool);

fn rows(path: &str, old: &str, new: &str) -> Vec<Row> {
    let d = diff_file(path, Some(old.as_bytes()), Some(new.as_bytes()));
    assert_eq!(d.fallback, None, "{path}");
    let mut r: Vec<Row> = d
        .entities
        .iter()
        .map(|e| {
            (
                e.change,
                e.name.clone(),
                e.from.clone(),
                e.signature,
                e.export,
                e.visibility,
            )
        })
        .collect();
    r.sort_by(|a, b| a.1.cmp(&b.1));
    r
}

fn row(change: DeltaKind, name: &str, from: Option<&str>, sig: bool) -> Row {
    (change, name.into(), from.map(Into::into), sig, false, false)
}

const TS_OLD: &str = "\
export function keep(a: number): number {
  return a + 1;
}

export function body(a: number): number {
  return a * 2;
}

export function gone(): void {
  console.log(\"bye\");
}

export function oldName(items: string[]): string {
  const out = items.map((s) => s.trim()).filter(Boolean);
  return out.join(\",\");
}

export function sig(a: number): number {
  return a - 1;
}
";

const TS_NEW: &str = "\
export function keep(a: number): number {
  return a + 1;
}

export function body(a: number): number {
  return a * 3;
}

export function newName(items: string[]): string {
  const out = items.map((s) => s.trim()).filter(Boolean);
  return out.join(\",\");
}

export function sig(a: number, b: number): number {
  return a - 1;
}

export function fresh(): string {
  return \"hi\";
}
";

const PY_OLD: &str = "\
def keep(a):
    return a + 1


def body(a):
    return a * 2


def gone():
    print(\"bye\")


def old_name(items):
    out = [s.strip() for s in items if s]
    return \",\".join(out)


def sig(a):
    return a - 1
";

const PY_NEW: &str = "\
def keep(a):
    return a + 1


def body(a):
    return a * 3


def new_name(items):
    out = [s.strip() for s in items if s]
    return \",\".join(out)


def sig(a, b=0):
    return a - 1


def fresh():
    return \"hi\"
";

const GO_OLD: &str = "\
package main

func Keep(a int) int {
\treturn a + 1
}

func Body(a int) int {
\treturn a * 2
}

func Gone() {
\tprintln(\"bye\")
}

func OldName(items []string) string {
\tout := strings.Join(items, \",\")
\treturn strings.TrimSpace(out)
}

func Sig(a int) int {
\treturn a - 1
}
";

const GO_NEW: &str = "\
package main

func Keep(a int) int {
\treturn a + 1
}

func Body(a int) int {
\treturn a * 3
}

func NewName(items []string) string {
\tout := strings.Join(items, \",\")
\treturn strings.TrimSpace(out)
}

func Sig(a int, b int) int {
\treturn a - 1
}

func Fresh() string {
\treturn \"hi\"
}
";

#[test]
fn fixtures_add_delete_modify_rename_signature() {
    use DeltaKind::*;
    let cases = [
        (
            "src/a.ts",
            TS_OLD,
            TS_NEW,
            ["body", "gone", "newName", "oldName", "sig", "fresh"],
        ),
        (
            "src/a.py",
            PY_OLD,
            PY_NEW,
            ["body", "gone", "new_name", "old_name", "sig", "fresh"],
        ),
        (
            "a.go",
            GO_OLD,
            GO_NEW,
            ["Body", "Gone", "NewName", "OldName", "Sig", "Fresh"],
        ),
    ];
    for (path, old, new, [body, gone, new_name, old_name, sig, fresh]) in cases {
        let mut want = vec![
            row(Modified, body, None, false),
            row(Deleted, gone, None, false),
            row(Renamed, new_name, Some(old_name), false),
            row(Modified, sig, None, true),
            row(Added, fresh, None, false),
        ];
        want.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(rows(path, old, new), want, "{path}");
    }
}

#[test]
fn line_counts_per_entity_and_file() {
    let d = diff_file("a.py", Some(PY_OLD.as_bytes()), Some(PY_NEW.as_bytes()));
    let body = d.entities.iter().find(|e| e.name == "body").unwrap();
    assert_eq!((body.added, body.removed), (1, 1));
    let fresh = d.entities.iter().find(|e| e.name == "fresh").unwrap();
    assert!(fresh.added >= 2 && fresh.removed == 0);
    let gone = d.entities.iter().find(|e| e.name == "gone").unwrap();
    assert!(gone.removed >= 2 && gone.added == 0);
    let sum: usize = d.entities.iter().map(|e| e.added).sum();
    assert_eq!(sum + d.other_added, d.added);
}

#[test]
fn export_and_visibility_flags() {
    // TS: `export` dropped; a member made private.
    let old = "export function f(a: number) {\n  return a;\n}\n\nclass C {\n  m(): number {\n    return 1;\n  }\n}\n";
    let new = "function f(a: number) {\n  return a;\n}\n\nclass C {\n  private m(): number {\n    return 1;\n  }\n}\n";
    let d = diff_file("x.ts", Some(old.as_bytes()), Some(new.as_bytes()));
    let f = d.entities.iter().find(|e| e.name == "f").unwrap();
    assert!(f.export && !f.visibility, "{f:?}");
    let m = d.entities.iter().find(|e| e.name == "C.m").unwrap();
    assert!(m.visibility && !m.export, "{m:?}");

    // Python: a member renamed to `_x` is a visibility change.
    let old = "class C:\n    def run(self, items):\n        out = [i * 2 for i in items]\n        return sum(out)\n";
    let new = "class C:\n    def _run(self, items):\n        out = [i * 2 for i in items]\n        return sum(out)\n";
    let d = diff_file("x.py", Some(old.as_bytes()), Some(new.as_bytes()));
    let r = d.entities.iter().find(|e| e.name == "C._run").unwrap();
    assert_eq!(r.change, DeltaKind::Renamed);
    assert!(r.visibility, "{r:?}");

    // Go: a top-level rename from upper to lower case leaves the API.
    let old = "package p\n\nfunc Parse(s string) int {\n\tn := len(s) * 2\n\treturn n + 1\n}\n";
    let new = "package p\n\nfunc parse(s string) int {\n\tn := len(s) * 2\n\treturn n + 1\n}\n";
    let d = diff_file("x.go", Some(old.as_bytes()), Some(new.as_bytes()));
    let p = &d.entities[0];
    assert_eq!((p.change, p.name.as_str()), (DeltaKind::Renamed, "parse"));
    assert!(p.export && !p.signature, "{p:?}");
}

#[test]
fn reindent_and_doc_comment_are_not_signature_changes() {
    let old = "def f(a, b):\n    return a\n";
    let new = "# Doc.\ndef f(a,  b):\n    return a + b\n";
    let d = diff_file("x.py", Some(old.as_bytes()), Some(new.as_bytes()));
    assert!(!d.entities[0].signature, "{:?}", d.entities);
}

#[test]
fn whole_file_added_and_deleted() {
    let d = diff_file("n.py", None, Some(PY_NEW.as_bytes()));
    assert!(d.entities.iter().all(|e| e.change == DeltaKind::Added));
    assert_eq!(d.entities.len(), 5);
    let d = diff_file("n.py", Some(PY_OLD.as_bytes()), None);
    assert!(d.entities.iter().all(|e| e.change == DeltaKind::Deleted));
    assert_eq!(d.removed, PY_OLD.lines().count());
}

#[test]
fn fallbacks_keep_line_counts() {
    let d = diff_file("notes.txt", Some(b"a\nb\n"), Some(b"a\nc\nd\n"));
    assert_eq!(d.fallback, Some(Fallback::Unsupported));
    assert_eq!((d.added, d.removed), (2, 1));
    let d = diff_file("x.py", Some(b"def f(:\n"), Some(b"def f():\n    pass\n"));
    assert!(matches!(d.fallback, Some(Fallback::Unparsed(_))));
    let d = diff_file("x.py", Some(&[0xff, 0xfe]), Some(b"x = 1\n"));
    assert_eq!(d.fallback, Some(Fallback::Binary));
    let big = "x = 1\n".repeat(MAX_FILE_BYTES / 6 + 1);
    let d = diff_file("x.py", Some(b""), Some(big.as_bytes()));
    assert_eq!(d.fallback, Some(Fallback::TooBig));
}

#[test]
fn headers_by_language() {
    let cases = [
        (
            Language::Python,
            "@deco(x=1)\ndef f(a: Dict[str, int]) -> int:\n    return 1\n",
            "@deco(x=1)\ndef f(a: Dict[str, int]) -> int",
        ),
        (
            Language::Go,
            "// Doc.\nfunc (s *S) M(a int) (int, error) {\n\treturn 0, nil\n}\n",
            "func (s *S) M(a int) (int, error) ",
        ),
        (
            Language::TypeScript,
            "export const f = (a = {}) => a;\n",
            "export const f = (a = {}) ",
        ),
        (
            Language::TypeScript,
            "/** doc */\nexport class A extends B {\n}\n",
            "export class A extends B ",
        ),
    ];
    for (lang, text, want) in cases {
        assert_eq!(header(lang, text), want);
    }
}

#[test]
fn unified_hunks() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let new = "a\nB\nc\nd\ne\nf\ng\nh\ni\n";
    let u = unified(old, new, 10, 10, 1);
    assert_eq!(
        u,
        "@@ -10,3 +10,3 @@\n a\n-b\n+B\n c\n@@ -17,1 +17,2 @@\n h\n+i\n"
    );
    let u = unified(old, new, 1, 1, 3);
    assert!(u.starts_with("@@ -1,8 +1,9 @@\n"), "{u}");
    assert_eq!(
        unified("x", "y", 1, 1, 0),
        "@@ -1,1 +1,1 @@\n-x\n\\ No newline at end of file\n+y\n\\ No newline at end of file\n"
    );
    assert_eq!(line_of("a\nb\nc", 4), 3);
}
