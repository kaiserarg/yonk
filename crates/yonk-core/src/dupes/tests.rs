use super::*;

fn prints(lang: Language, src: &str) -> Vec<FnPrint> {
    let opts = DupesOptions {
        min_tokens: 10,
        ..DupesOptions::default()
    };
    fingerprint_source(lang, src, &opts).expect("parses")
}

fn one(lang: Language, src: &str) -> Fingerprint {
    let mut p = prints(lang, src);
    assert_eq!(p.len(), 1, "expected one function in {src}");
    p.remove(0).print
}

const TS_A: &str = r#"
// Format a date as YYYY-MM-DD.
export function formatDate(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}
"#;

const TS_B: &str = r#"
/** ISO day string */
export function fmtDay(when: Date): string {
    const year = when.getFullYear();
    const month = String(when.getMonth() + 1).padStart(2, '0');
    const dd = String(when.getDate()).padStart(2, '0');
    return `${year}-${month}-${dd}`;
}
"#;

const PY_A: &str = r#"
def chunk(items, size):
    """Split items into lists of at most size."""
    out = []
    for i in range(0, len(items), size):
        out.append(items[i:i + size])
    return out
"#;

const PY_B: &str = r#"
def batched(xs, n):
    # different names, same logic
    result = []
    for start in range(0, len(xs), n):
        result.append(xs[start:start + n])
    return result
"#;

const GO_A: &str = r#"package util

func Sum(xs []int) int {
	total := 0
	for _, x := range xs {
		total += x
	}
	return total
}
"#;

const GO_B: &str = r#"package util

// Add up the values.
func Total(values []int) int {
	acc := 0
	for _, v := range values {
		acc += v
	}
	return acc
}
"#;

#[test]
fn alpha_renamed_copies_match_exactly() {
    for (lang, a, b) in [
        (Language::TypeScript, TS_A, TS_B),
        (Language::Python, PY_A, PY_B),
        (Language::Go, GO_A, GO_B),
    ] {
        let (fa, fb) = (one(lang, a), one(lang, b));
        assert_eq!(fa.exact, fb.exact, "{lang:?}: clones must hash equal");
        assert_eq!(similarity(&fa, &fb), 1.0, "{lang:?}");
    }
}

#[test]
fn different_logic_is_not_similar() {
    let other = r#"
def flatten(rows):
    out = []
    for row in rows:
        if row is None:
            continue
        for cell in row:
            out.extend(cell.split(","))
    return sorted(set(out))
"#;
    let s = similarity(&one(Language::Python, PY_A), &one(Language::Python, other));
    assert!(s < 0.5, "unrelated functions scored {s}");
}

#[test]
fn member_names_are_kept() {
    // Same shape, different fields read: not the same helper.
    let a = "function f(u) { return u.firstName + ' ' + u.lastName + ' ' + u.middleName; }\n";
    let b = "function g(o) { return o.street + ' ' + o.city + ' ' + o.zipCode; }\n";
    let (fa, fb) = (one(Language::JavaScript, a), one(Language::JavaScript, b));
    assert_ne!(fa.exact, fb.exact);
}

#[test]
fn near_copy_with_extra_statement_is_similar() {
    let extra = r#"
def chunk_list(items, size):
    if size <= 0:
        raise ValueError("size")
    out = []
    for i in range(0, len(items), size):
        out.append(items[i:i + size])
    return out
"#;
    let s = similarity(&one(Language::Python, PY_A), &one(Language::Python, extra));
    assert!((0.5..1.0).contains(&s), "near copy scored {s}");
}

#[test]
fn small_functions_are_ignored() {
    let src = "function id(x) { return x; }\n";
    let opts = DupesOptions::default();
    assert!(fingerprint_source(Language::JavaScript, src, &opts)
        .unwrap()
        .is_empty());
}

#[test]
fn methods_are_fingerprinted_with_lines() {
    let src = "class Cart {\n  total(items) {\n    let t = 0;\n    for (const i of items) { t += i.price * i.qty; }\n    return t;\n  }\n}\n";
    let p = prints(Language::JavaScript, src);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].name, "Cart.total");
    assert_eq!(p[0].kind, EntityKind::Method);
    assert_eq!(p[0].lines, (2, 6));
}

#[test]
fn syntax_errors_are_errors() {
    assert!(fingerprint_source(Language::Python, "def f(:\n", &DupesOptions::default()).is_err());
}

#[test]
fn index_groups_near_duplicates() {
    let mut index: Index<&str> = Index::new();
    index.insert("ts_a", one(Language::TypeScript, TS_A));
    index.insert("py_a", one(Language::Python, PY_A));
    index.insert("ts_b", one(Language::TypeScript, TS_B));
    index.insert("go_a", one(Language::Go, GO_A));
    index.insert("py_b", one(Language::Python, PY_B));
    index.insert("go_b", one(Language::Go, GO_B));
    let pairs = index.pairs(0.8, |_, _| true);
    let groups: Vec<Vec<&str>> = index
        .groups(&pairs)
        .into_iter()
        .map(|g| g.into_iter().map(|i| index.get(i).unwrap().loc).collect())
        .collect();
    assert_eq!(
        groups,
        vec![
            vec!["ts_a", "ts_b"],
            vec!["py_a", "py_b"],
            vec!["go_a", "go_b"]
        ]
    );
    // `keep` can drop pairs, e.g. two functions from the same source.
    assert!(index.pairs(0.8, |a, b| a[..2] != b[..2]).is_empty());
}

#[test]
fn index_similar_ranks_best_first() {
    let mut index: Index<u32> = Index::new();
    index.insert(0, one(Language::Python, PY_A));
    index.insert(1, one(Language::Go, GO_A));
    let hits = index.similar(&one(Language::Python, PY_B), 0.8);
    assert_eq!(hits, vec![(0, 1.0)]);
    assert!(index
        .similar(&one(Language::Go, GO_B), 0.8)
        .iter()
        .all(|&(i, _)| i == 1));
}

#[test]
fn from_parts_round_trips() {
    let f = one(Language::Go, GO_A);
    let g = Fingerprint::from_parts(
        f.exact,
        f.tokens,
        f.shingles.iter().rev().copied().collect(),
    );
    assert_eq!(f, g);
}

/// Each row: a function, a copy that must hash equal, and a variant that
/// must not.
fn assert_equal_and_not(rows: &[(Language, &str, &str, &str)]) {
    for &(lang, base, same, other) in rows {
        let f = one(lang, base);
        assert_eq!(f.exact, one(lang, same).exact, "{base}\n==\n{same}");
        assert_ne!(f.exact, one(lang, other).exact, "{base}\n!=\n{other}");
    }
}

#[test]
fn python_member_and_keyword_names_are_kept() {
    assert_equal_and_not(&[
        (
            Language::Python,
            "def f(o, n):\n    n = n + o.total\n    return n\n",
            // A local that happens to share the member's name.
            "def f(o, total):\n    total = total + o.total\n    return total\n",
            "def f(o, n):\n    n = n + o.count\n    return n\n",
        ),
        (
            Language::Python,
            "def f(n):\n    return load(size=n, name=n)\n",
            "def f(size):\n    return load(size=size, name=size)\n",
            "def f(n):\n    return load(count=n, name=n)\n",
        ),
    ]);
}

#[test]
fn go_block_layout_is_ignored() {
    assert_equal_and_not(&[(
        Language::Go,
        "package p\n\nfunc f(a int, b int) int {\n\tif a < b { return a }\n\treturn b\n}\n",
        "package p\n\nfunc f(a int, b int) int {\n\n\tif a < b {\n\t\treturn a\n\n\t}\n\treturn b }\n",
        "package p\n\nfunc f(a int, b int) int {\n\tif a < b { return b }\n\treturn b\n}\n",
    )]);
}

#[test]
fn python_line_continuations_are_layout() {
    assert_equal_and_not(&[(
        Language::Python,
        "def f(a, b):\n    c = a + b\n    return c\n",
        "def f(a, b):\n    c = a + \\\n        b\n    return c\n",
        "def f(a, b):\n    c = a - \\\n        b\n    return c\n",
    )]);
}

#[test]
fn interpolated_code_counts_but_string_text_does_not() {
    assert_equal_and_not(&[
        (
            Language::TypeScript,
            "function f(a, b) { return `x${a}\\n` + b; }\n",
            "function f(c, d) { return `${c} other` + d; }\n",
            "function f(a, b) { return `x${b}\\n` + b; }\n",
        ),
        (
            Language::Python,
            "def f(a, b):\n    return f\"x{a}\\n\" + b\n",
            "def f(c, d):\n    return f'{c} other' + d\n",
            "def f(a, b):\n    return f\"x{b}\\n\" + b\n",
        ),
        (
            Language::Python,
            "def f(a, b):\n    return \"xy\" + a + b\n",
            "def f(a, b):\n    return \"x\" 'y' + a + b\n",
            "def f(a, b):\n    return \"x\" f'{b}' + a + b\n",
        ),
        (
            Language::Tsx,
            "function f(a) { return <p id=\"x\" name={a.id}>{a.name}</p>; }\n",
            "function f(b) { return <p id=\"&amp;y\" name={b.id}>{b.name}</p>; }\n",
            "function f(a) { return <p id=\"x\" name={a.id}>{a.id}</p>; }\n",
        ),
    ]);
}
