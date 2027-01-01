//! One side renames a member of another type wherever the file uses it, and
//! the other side adds code that uses the old name, so near that git conflicts.
//! The entity merge must not be clean: the result uses a name that is gone.

use std::path::Path;
use yonk_core::line::{merge_lines, ConflictStyle, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// The method that both sides are about, what ours makes of it, and a method
/// that theirs adds behind it, in a file `head` ... `tail`.
struct Case {
    path: &'static str,
    head: &'static str,
    method: &'static str,
    renamed: &'static str,
    added: &'static str,
    tail: &'static str,
}

const CSHARP: Case = Case {
    path: "T.cs",
    head: "class T\n{\n",
    method: "    public Task Related()\n        => AssertQuery(ss => ss.Select(e => e.RequiredRelated));\n\n",
    renamed: "    public Task Associate()\n        => AssertQuery(ss => ss.Select(e => e.RequiredAssociate));\n\n",
    added: "    public Task Related_int()\n        => AssertQuery(ss => ss.Select(e => e.RequiredRelated.Int));\n\n",
    tail: "    public Task Last()\n        => AssertQuery(ss => ss.Select(e => e.Items));\n}\n",
};

const CASES: [Case; 6] = [
    CSHARP,
    Case {
        path: "T.java",
        head: "class T {\n",
        method: "    Object related(Root e) {\n        return e.requiredRelated;\n    }\n\n",
        renamed: "    Object associate(Root e) {\n        return e.requiredAssociate;\n    }\n\n",
        added: "    int relatedInt(Root e) {\n        return e.requiredRelated.number;\n    }\n\n",
        tail: "    int last(Root e) {\n        return e.items;\n    }\n}\n",
    },
    Case {
        path: "t.ts",
        head: "export class T {\n",
        method: "  related(e: Root) {\n    return e.requiredRelated;\n  }\n\n",
        renamed: "  associate(e: Root) {\n    return e.requiredAssociate;\n  }\n\n",
        added: "  relatedInt(e: Root) {\n    return e?.requiredRelated.int;\n  }\n\n",
        tail: "  last(e: Root) {\n    return e.items;\n  }\n}\n",
    },
    Case {
        path: "t.py",
        head: "class T:\n",
        method: "    def related(self, e):\n        return e.required_related\n\n",
        renamed: "    def associate(self, e):\n        return e.required_associate\n\n",
        added: "    def related_int(self, e):\n        return e.required_related.int\n\n",
        tail: "    def last(self, e):\n        return e.items\n",
    },
    Case {
        path: "t.go",
        head: "package t\n\n",
        method: "func related(e Root) any {\n\treturn e.RequiredRelated\n}\n\n",
        renamed: "func associate(e Root) any {\n\treturn e.RequiredAssociate\n}\n\n",
        added: "func relatedInt(e Root) int {\n\treturn e.RequiredRelated.Int\n}\n\n",
        tail: "func last(e Root) any {\n\treturn e.Items\n}\n",
    },
    Case {
        path: "t.rs",
        head: "use crate::Root;\n\n",
        method: "fn related(e: Root) -> Part {\n    e.required_related\n}\n\n",
        renamed: "fn associate(e: Root) -> Part {\n    e.required_associate\n}\n\n",
        added: "fn related_int(e: Root) -> i32 {\n    e.required_related.int\n}\n\n",
        tail: "fn last(e: Root) -> i32 {\n    e.items\n}\n",
    },
];

impl Case {
    fn base(&self) -> String {
        [self.head, self.method, self.tail].concat()
    }

    fn renamer(&self) -> String {
        [self.head, self.renamed, &self.renamed_tail()].concat()
    }

    /// Ours also renames the method behind the new one, so git conflicts.
    fn renamed_tail(&self) -> String {
        self.tail.replacen("ast(", "atest(", 1)
    }

    fn user(&self) -> String {
        [self.head, self.method, self.added, self.tail].concat()
    }
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = ConflictStyle::Diff3;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

fn git_conflicts(base: &str, ours: &str, theirs: &str) -> bool {
    !merge_lines(base, ours, theirs, &Labels::default()).is_clean()
}

/// The lines outside and inside the conflicts of `text`.
fn split(text: &str) -> (String, String) {
    let (mut out, mut inside, mut open) = (String::new(), String::new(), false);
    for line in text.split_inclusive('\n') {
        open |= line.starts_with("<<<<<<<");
        if open { &mut inside } else { &mut out }.push_str(line);
        open &= !line.starts_with(">>>>>>>");
    }
    (out, inside)
}

#[test]
fn a_new_use_of_a_renamed_member_is_a_conflict() {
    for case in &CASES {
        for crlf in [false, true] {
            let text = |s: String| if crlf { s.replace('\n', "\r\n") } else { s };
            let [base, a, b] = [case.base(), case.renamer(), case.user()].map(text);
            for (ours, theirs) in [(&a, &b), (&b, &a)] {
                let path = case.path;
                assert!(git_conflicts(&base, ours, theirs), "{path}");
                let MergeOutcome::Conflict { merged, conflicts } = merge(path, &base, ours, theirs)
                else {
                    panic!("{path}: a clean merge");
                };
                assert_eq!(conflicts, 1, "{path}:\n{merged}");
                let (out, inside) = split(&merged);
                let added = text(case.added.to_owned());
                assert!(inside.contains(added.trim_end()), "{path}:\n{merged}");
                // The rest is merged: the rename stands, and is not in doubt.
                assert_eq!(out, a, "{path}");
            }
        }
    }
}

/// Merges that stay clean, though git conflicts in each.
#[test]
fn other_uses_stay_clean() {
    let c = &CSHARP;
    let new_name = c.added.replace("RequiredRelated", "RequiredAssociate");
    let kept = "    public Task Kept()\n        => Check(x => x.RequiredRelated);\n\n";
    let with = |parts: &[&str]| parts.concat();
    let cases = [
        (
            "the new code has the new name",
            c.base(),
            c.renamer(),
            with(&[c.head, c.method, &new_name, c.tail]),
        ),
        (
            "the side still uses the old name elsewhere",
            with(&[c.head, kept, c.method, c.tail]),
            with(&[c.head, kept, c.renamed, &c.renamed_tail()]),
            with(&[c.head, kept, c.method, c.added, c.tail]),
        ),
        (
            "the side changed to a member that base knows",
            c.base(),
            with(&[
                c.head,
                &c.renamed.replace("RequiredAssociate", "Items"),
                &c.renamed_tail(),
            ]),
            c.user(),
        ),
    ];
    for (what, base, a, b) in &cases {
        for (ours, theirs) in [(a, b), (b, a)] {
            assert!(git_conflicts(base, ours, theirs), "{what}");
            let got = merge(c.path, base, ours, theirs);
            assert!(matches!(got, MergeOutcome::Clean(_)), "{what}: {got:?}");
        }
    }
}

/// `yonk check` follows an import to the module that no longer has the name,
/// so the merge of this file stays clean.
#[test]
fn a_name_of_a_module_is_left_to_the_check() {
    let cases = [
        ("t.ts", "import * as e from './e';\n", "  "),
        ("t.js", "const e = require('./e');\n", "  "),
        ("t.py", "import lib.e\n", "    "),
        ("t.py", "import lib as e\n", "    "),
        ("t.go", "package t\n\nimport \"lib/e\"\n", "\t"),
        ("t.go", "package t\n\nimport e \"lib\"\n", "\t"),
    ];
    for (path, head, indent) in cases {
        let def = |name: &str, used: &str| match path {
            "t.py" if head.contains("lib.e") => format!("def {name}():\n{indent}lib.e.{used}()\n"),
            "t.py" => format!("def {name}():\n{indent}e.{used}()\n"),
            "t.go" => format!("func {name}() {{\n{indent}e.{used}()\n}}\n"),
            _ => format!("function {name}() {{\n{indent}e.{used}();\n}}\n"),
        };
        for module in [true, false] {
            // Without the import `e` is a value from who knows where.
            if !module && head.contains("lib.e") {
                continue;
            }
            let head = match (module, path) {
                (true, _) => head,
                (false, "t.go") => "package t\n\nvar e = f()\n",
                (false, "t.py") => "e = f()\n",
                (false, _) => "const e = f();\n",
            };
            let file = |defs: &[String]| format!("{head}\n{}", defs.concat());
            let base = file(&[def("a", "Old"), def("b", "Other")]);
            let ours = file(&[def("a", "New"), def("z", "Other")]);
            let theirs = file(&[def("a", "Old"), def("c", "Old"), def("b", "Other")]);
            assert!(git_conflicts(&base, &ours, &theirs), "{path}");
            let got = merge(path, &base, &ours, &theirs);
            let clean = matches!(got, MergeOutcome::Clean(_));
            assert_eq!(clean, module, "{path}: {head}{got:?}");
        }
    }
}

/// Where git is clean too, the old name may still work (`getRequest` next to
/// `getRequest2`): Yonk asks no more than git.
#[test]
fn no_conflict_where_git_has_none() {
    let c = &CSHARP;
    let far = "    public Task Far()\n        => AssertQuery(ss => ss.Select(e => e.Others));\n\n";
    let base = [c.head, c.method, far, far, c.tail].concat();
    let base = base.replacen("Far", "Near", 1);
    let ours = base.replace(c.method, c.renamed);
    let theirs = base.replace(c.tail, &[c.added, c.tail].concat());
    assert!(!git_conflicts(&base, &ours, &theirs));
    let got = merge(c.path, &base, &ours, &theirs);
    assert!(matches!(got, MergeOutcome::Clean(_)), "{got:?}");
}

/// An edit of a line, not a new one: the block has all three versions of it.
#[test]
fn a_changed_line_that_uses_the_old_name() {
    let base = "const a = (e: R) => e.old;\nconst b = (e: R) => e.items;\n";
    let ours =
        "const z = 1;\nconst y = 2;\nconst a = (e: R) => e.fresh;\nconst b = (e: R) => e.items;\n";
    let theirs = "const a = (e: R) => e.old;\nconst b = (e: R) => e.old.items;\n";
    assert!(git_conflicts(base, ours, theirs));
    let MergeOutcome::Conflict { merged, .. } = merge("t.ts", base, ours, theirs) else {
        panic!("a clean merge");
    };
    let want = "const z = 1;\nconst y = 2;\nconst a = (e: R) => e.fresh;\n<<<<<<< ours\nconst b = (e: R) => e.items;\n||||||| base\nconst b = (e: R) => e.items;\n=======\nconst b = (e: R) => e.old.items;\n>>>>>>> theirs\n";
    assert_eq!(merged, want);
}

/// A query in a string, by what its column stands between.
fn query(quoted: &str, name: &str) -> String {
    quoted.replace("NAME", name)
}

/// `texts` ([base, renamer, user]) of a file with one test that has `column`
/// in its query, and one the user adds behind it with `used`.
fn queries(path: &str, column: &str, used: &str) -> [String; 3] {
    let test = |name: &str, sql: &str| match path {
        "t.cs" => format!(
            "    public void {name}()\n    {{\n        AssertSql(\n            \"\"\"\nSELECT {sql}\nFROM t AS r\n\"\"\");\n    }}\n\n"
        ),
        "t.py" => format!("    def {name}(self):\n        self.sql(\"\"\"\n        SELECT {sql}\n        \"\"\")\n\n"),
        "t.go" => format!("func {name}() {{\n\tsql(\"SELECT {}\")\n}}\n\n", sql.replace('"', "\\\"")),
        "t.java" => format!("    void {name}() {{\n        sql(\"SELECT {}\");\n    }}\n\n", sql.replace('"', "\\\"")),
        "t.rs" => format!("fn {name}() {{\n    sql(r#\"SELECT {sql}\"#);\n}}\n\n"),
        "t.js" => format!("  {name}() {{\n    sql(`SELECT ${{all}} {}`);\n  }}\n\n", sql.replace('`', "\\`")),
        _ => format!("  {name}() {{\n    sql('SELECT {sql}');\n  }}\n\n"),
    };
    let (head, tail) = match path {
        "t.go" => ("package t\n\n", ""),
        "t.rs" => ("use crate::sql;\n\n", ""),
        "t.py" => ("class T:\n", ""),
        _ => ("class T {\n", "}\n"),
    };
    let last = "items";
    let [old, new] = ["related", "associate"].map(|name| query(column, name));
    [
        [head, &test("a", &old), &test("last", last), tail].concat(),
        [head, &test("b", &new), &test("latest", last), tail].concat(),
        [head, &test("a", &old), &test("c", used), &test("last", last), tail].concat(),
    ]
}

/// Whether the merge of `texts` is clean, the same with the sides swapped.
/// Git conflicts in all of them.
fn clean(path: &str, [base, a, b]: &[String; 3]) -> bool {
    assert!(git_conflicts(base, a, b), "{path}:\n{base}\n{a}\n{b}");
    let [one, two] = [(a, b), (b, a)].map(|(ours, theirs)| {
        let got = merge(path, base, ours, theirs);
        if let MergeOutcome::Conflict { merged, .. } = &got {
            let (out, inside) = split(merged);
            assert!(inside.contains("related"), "{path}:\n{merged}");
            assert_eq!(&out, a, "{path}");
        }
        matches!(got, MergeOutcome::Clean(_))
    });
    assert_eq!(one, two, "{path}");
    one
}

const PATHS: [&str; 7] = ["t.cs", "t.java", "t.ts", "t.js", "t.py", "t.go", "t.rs"];

#[test]
fn a_new_query_with_a_renamed_column_is_a_conflict() {
    for path in PATHS {
        for column in ["[r].[NAME]", "r[\"NAME\"]", "`NAME`", "r.NAME"] {
            // Go's and Java's tests have the backslash too: `\"NAME\"`.
            let used = query(column, "related") + ", 1";
            let texts = queries(path, column, &used);
            assert!(!clean(path, &texts), "{path}: {column}");
        }
    }
}

/// Words of strings that aren't the renamed column.
#[test]
fn other_words_of_a_string_stay_clean() {
    for path in PATHS {
        for (what, column, used) in [
            ("a column of another table", "r.NAME", "o.related"),
            ("a path", "app.r.NAME", "app.r.related, 1"),
            ("prose", "the NAME one", "the related two"),
            ("a word of prose for a column", "[NAME]", "the related two"),
        ] {
            assert!(clean(path, &queries(path, column, used)), "{path}: {what}");
        }
        // The side has the old name in another string.
        let [base, a, b] = queries(path, "[NAME]", "[related], 1");
        let kept = [&base, &a, &b].map(|t| t.replace("items", "related"));
        assert!(clean(path, &kept), "{path}: kept");
    }
    // The quotes of the literal itself, with a prefix too.
    for (path, open, close) in [
        ("t.cs", "@\"", "\""),
        ("t.cs", "\"", "\""),
        ("t.py", "r\"", "\""),
        ("t.py", "\"\"\"", "\"\"\""),
        ("t.go", "`", "`"),
    ] {
        let def = |name: &str, key: &str| match path {
            "t.cs" => format!("    void {name}()\n    {{\n        Use({open}{key}{close});\n    }}\n\n"),
            "t.py" => format!("def {name}():\n    use({open}{key}{close})\n\n"),
            _ => format!("func {name}() {{\n\tuse({open}{key}{close})\n}}\n\n"),
        };
        let file = |defs: &[String]| match path {
            "t.cs" => format!("class T\n{{\n{}}}\n", defs.concat()),
            "t.py" => defs.concat(),
            _ => format!("package t\n\n{}", defs.concat()),
        };
        let last = |name: &str| def(name, "items");
        let texts = [
            file(&[def("a", "related"), last("last")]),
            file(&[def("b", "associate"), last("latest")]),
            file(&[def("a", "related"), def("c", "related"), last("last")]),
        ];
        assert!(clean(path, &texts), "{path}: {open}");
    }
}

/// The property keeps its name in code and the column gets a new one: new code
/// with the property is right.
#[test]
fn names_in_code_and_in_strings_are_apart() {
    let def = |name: &str, body: &str| {
        format!("    void {name}()\n    {{\n        {body}\n    }}\n\n")
    };
    let file = |defs: &[String]| format!("class T\n{{\n{}}}\n", defs.concat());
    let both = "Sql(e.Related, \"SELECT [Related]\");";
    let column = "Sql(e.Related, \"SELECT [Associate]\");";
    let last = |name: &str| def(name, "Sql(e.Items);");
    let texts = |used: &str| {
        [
            file(&[def("A", both), last("Last")]),
            file(&[def("B", column), last("Latest")]),
            file(&[def("A", both), def("C", used), last("Last")]),
        ]
    };
    let [base, a, b] = texts("Sql(e.Related);");
    assert!(git_conflicts(&base, &a, &b));
    let got = merge("t.cs", &base, &a, &b);
    assert!(matches!(got, MergeOutcome::Clean(_)), "{got:?}");
    let [base, a, b] = texts("Sql(\"SELECT 1, [Related]\");");
    let got = merge("t.cs", &base, &a, &b);
    assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
}

/// The renamed column also moved in one list, where the diff pairs it with
/// another column.
#[test]
fn a_column_that_also_moved_in_a_list() {
    let test = |name: &str, sql: &str| {
        format!("    void {name}()\n    {{\n        Sql(\"{sql}\");\n    }}\n\n")
    };
    let file = |defs: &[String]| format!("class T\n{{\n{}}}\n", defs.concat());
    let [old, new] = ["related", "associate"].map(|n| format!("SELECT [{n}] FROM t"));
    let kept = |sql: &str| ["K", "L", "M"].map(|n| test(n, sql)).concat();
    let last = |name: &str| test(name, "SELECT 1");
    let base = file(&[kept(&old), test("A", "[Id], [related]"), last("Last")]);
    let a = file(&[kept(&new), test("B", "[associate], [Size]"), last("Latest")]);
    let b = file(&[
        kept(&old),
        test("A", "[Id], [related]"),
        test("C", "[related], 1"),
        last("Last"),
    ]);
    assert!(!clean("t.cs", &[base, a, b]));
}

/// `1.2` in a string is a number, and the new code can want the old one.
#[test]
fn a_version_in_a_string_is_no_column() {
    for path in PATHS {
        let numbers = |t: String| t.replace("related", "2").replace("associate", "3");
        let texts = queries(path, "v1.NAME", "v1.related, 1").map(numbers);
        assert!(clean(path, &texts), "{path}");
    }
}

/// How a language writes an override that calls the base class's method, in a
/// class `head` ... `tail`.
struct Overrides {
    path: &'static str,
    head: &'static str,
    /// `@` is the method's name.
    method: &'static str,
    tail: &'static str,
}

const OVERRIDES: [Overrides; 6] = [
    Overrides {
        path: "T.cs",
        head: "class SqlTest : TestBase\n{\n",
        method: "    public override Task @(bool a)\n        => Check(() => base.@(a));\n\n",
        tail: "}\n",
    },
    // No call of the base class's method.
    Overrides {
        path: "T.cs",
        head: "class SqlTest : TestBase\n{\n",
        method: "    public override Task @(bool a)\n    {\n        return Check(a);\n    }\n\n",
        tail: "}\n",
    },
    Overrides {
        path: "T.java",
        head: "class SqlTest extends TestBase {\n",
        method: "    @Override\n    Task @(boolean a) {\n        return check(super.@(a));\n    }\n\n",
        tail: "}\n",
    },
    Overrides {
        path: "t.ts",
        head: "class SqlTest extends TestBase {\n",
        method: "  override @(a: boolean) {\n    return check(a);\n  }\n\n",
        tail: "}\n",
    },
    Overrides {
        path: "t.js",
        head: "class SqlTest extends TestBase {\n",
        method: "  @(a) {\n    return check(super.@(a));\n  }\n\n",
        tail: "}\n",
    },
    Overrides {
        path: "t.py",
        head: "class SqlTest(TestBase):\n",
        method: "    def @(self, a):\n        return check(super().@(a))\n\n",
        tail: "",
    },
];

impl Overrides {
    fn file(&self, names: &[&str]) -> String {
        // `@Override` is no name.
        let method = |n: &&str| {
            let text = self.method.replace("@Override", "%");
            text.replace('@', n).replace('%', "@Override")
        };
        let methods: String = names.iter().map(method).collect();
        [self.head, &methods, self.tail].concat()
    }

    /// The merge of files with overrides of these names, ours first.
    fn merge(&self, names: [&[&str]; 3]) -> MergeOutcome {
        let [base, ours, theirs] = names.map(|n| self.file(n));
        assert!(git_conflicts(&base, &ours, &theirs), "{}", self.path);
        merge(self.path, &base, &ours, &theirs)
    }
}

const RELATED: [&str; 3] = [
    "select_related",
    "select_optional_related",
    "select_related_twice",
];
const ASSOCIATE: [&str; 3] = [
    "select_associate",
    "select_optional_associate",
    "select_associate_twice",
];

#[test]
fn an_added_override_with_the_word_that_the_other_side_replaced_is_a_conflict() {
    let camel = |names: [&'static str; 3]| match names[0] {
        "select_related" => ["selectRelated", "selectOptionalRelated", "selectRelatedTwice"],
        _ => ["selectLinkedItem", "selectOptionalLinkedItem", "selectLinkedItemTwice"],
    };
    for case in &OVERRIDES {
        for (base, renamed, new) in [
            (RELATED, ASSOCIATE, "select_unmapped_related"),
            (camel(RELATED), camel(ASSOCIATE), "selectUnmappedRelated"),
        ] {
            let added = [base[0], base[1], new, base[2]];
            for names in [[&base[..], &renamed, &added], [&base, &added, &renamed]] {
                let MergeOutcome::Conflict { merged, conflicts } = case.merge(names) else {
                    panic!("{}: a clean merge", case.path);
                };
                assert_eq!(conflicts, 1, "{}:\n{merged}", case.path);
                let (out, inside) = split(&merged);
                assert!(inside.contains(new), "{}:\n{merged}", case.path);
                assert!(!out.contains(new), "{}:\n{merged}", case.path);
                // The rename stands outside the conflict.
                assert!(out.contains(renamed[0]), "{}:\n{merged}", case.path);
            }
        }
    }
}

#[test]
fn other_added_overrides_stay_clean() {
    let [a, b, c] = RELATED;
    let [x, y, z] = ASSOCIATE;
    let (kept, last) = ("keep_related", "last_related");
    let (one, two) = ("select_scalar", "select_twice");
    let cases: [(&str, [&[&str]; 3]); 6] = [
        (
            "a name without the word",
            [&[a, b, c], &[x, y, z], &[a, b, "unmapped_scalar", c]],
        ),
        (
            "a word that is only part of another",
            [&[a, b, c], &[x, y, z], &[a, b, "select_unrelated", c]],
        ),
        (
            "a side that still has the word in half of the names",
            [
                &[kept, a, b, last],
                &[kept, x, y, last],
                &[kept, a, "unmapped_related", b, last],
            ],
        ),
        (
            "one override with the word",
            [&[one, two, a], &[one, two, x], &[one, two, "unmapped_related", a]],
        ),
        (
            "another new word in each",
            [
                &[a, b, c],
                &[x, "select_optional_child", "select_item_twice"],
                &[a, b, "unmapped_related", c],
            ],
        ),
        (
            "the new word",
            [&[a, b, c], &[x, y, z], &[a, b, "unmapped_associate", c]],
        ),
    ];
    for case in &OVERRIDES {
        for (what, names) in cases {
            let MergeOutcome::Clean(text) = case.merge(names) else {
                panic!("{}: {what}: a conflict", case.path);
            };
            assert!(text.contains(names[2][2]), "{}: {what}:\n{text}", case.path);
        }
    }
}

/// People miss a few names in a rename.
#[test]
fn a_rename_that_left_one_override_as_it_was() {
    let [a, b, c] = RELATED;
    let [x, _, z] = ASSOCIATE;
    for case in &OVERRIDES {
        let names: [&[&str]; 3] = [&[b, a, c], &[b, x, z], &[b, a, "unmapped_related", c]];
        let MergeOutcome::Conflict { merged, conflicts } = case.merge(names) else {
            panic!("{}: a clean merge", case.path);
        };
        assert_eq!(conflicts, 1, "{}:\n{merged}", case.path);
        assert!(!split(&merged).0.contains("unmapped_related"), "{merged}");
    }
}

#[test]
fn methods_that_override_nothing_stay_clean() {
    let case = Overrides {
        path: "T.cs",
        head: "class SqlTest\n{\n",
        method: "    public Task @(bool a)\n        => Check(a);\n\n",
        tail: "}\n",
    };
    let [a, b, c] = RELATED;
    let added = [a, b, "select_unmapped_related", c];
    let merged = case.merge([&RELATED, &ASSOCIATE, &added]);
    assert!(matches!(merged, MergeOutcome::Clean(_)), "{merged:?}");
}
