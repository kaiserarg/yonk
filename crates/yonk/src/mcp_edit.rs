//! MCP tool `yonk_edit`: `yonk edit` for agents that call tools directly.
//!
//! Builds the same [`edit_cmd::Op`] the CLI builds and runs
//! [`edit_cmd::edit`], so the tool returns exactly what the command prints.
//! Paths are relative to the server's working directory. Refusals (missing
//! or ambiguous entity, an edit that would break the file, another agent's
//! claim) come back as tool errors (`isError: true`).

use serde_json::{json, Value};

use crate::edit_cmd::{self, CommonArgs, Op};
use crate::mcp::Tool;

type ToolResult = std::result::Result<String, String>;

pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "yonk_edit",
        description: EDIT_DESCRIPTION,
        input_schema: edit_schema,
        handler: edit_tool,
    }]
}

// One short sentence, and only the main arguments in the schema: tool
// definitions load into every session (budget in `mcp::tests`). `dry_run`,
// `file_wide`, `force` and `json` still work; the ops' details live in `docs/mcp.md`.
const EDIT_DESCRIPTION: &str = "Edit one entity by name, with no old text to match.";

fn edit_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "target": { "type": "string" },
            "op": {
                "type": "string",
                "enum": ["replace", "insert_after", "insert_before", "delete", "rename", "patch"]
            },
            "text": { "type": "string" },
            "old": { "type": "string" },
            "new": { "type": "string" },
            "new_name": { "type": "string" }
        },
        "required": ["target", "op"]
    })
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn bool_arg(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

fn op(args: &Value) -> Result<Op, String> {
    let text = || {
        str_arg(args, "text")?
            .map(str::to_string)
            .ok_or_else(|| "`text` is required for this op".to_string())
    };
    match str_arg(args, "op")?.ok_or("`op` is required")? {
        "replace" => Ok(Op::Replace(text()?)),
        "insert_after" => Ok(Op::InsertAfter(text()?)),
        "insert_before" => Ok(Op::InsertBefore(text()?)),
        "delete" => Ok(Op::Delete),
        "rename" => Ok(Op::Rename {
            new: str_arg(args, "new_name")?
                .ok_or("`new_name` is required for rename")?
                .to_string(),
            file_wide: bool_arg(args, "file_wide")?,
        }),
        "patch" => Ok(Op::Patch {
            old: str_arg(args, "old")?
                .ok_or("`old` is required for patch")?
                .to_string(),
            new: str_arg(args, "new")?
                .ok_or("`new` is required for patch")?
                .to_string(),
        }),
        other => Err(format!(
            "unknown op `{other}`; use replace, insert_after, insert_before, delete, rename or patch"
        )),
    }
}

fn edit_tool(args: &Value) -> ToolResult {
    let common = CommonArgs {
        target: str_arg(args, "target")?
            .ok_or("`target` is required")?
            .to_string(),
        dry_run: bool_arg(args, "dry_run")?,
        json: bool_arg(args, "json")?,
        force: bool_arg(args, "force")?,
        no_claim: false,
        agent: None,
    };
    let op = op(args)?;
    match edit_cmd::edit(&common, &op) {
        Ok(o) if o.code == 0 => Ok(o.out),
        Ok(o) => Err(o.out.trim_end().to_string()),
        Err(e) => Err(format!("yonk edit: {e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_parsing() {
        assert!(matches!(
            op(&json!({"op": "replace", "text": "x"})),
            Ok(Op::Replace(t)) if t == "x"
        ));
        assert!(op(&json!({"op": "replace"})).is_err());
        assert!(matches!(
            op(&json!({"op": "rename", "new_name": "y", "file_wide": true})),
            Ok(Op::Rename {
                file_wide: true,
                ..
            })
        ));
        assert!(op(&json!({"op": "rename"})).is_err());
        assert!(matches!(op(&json!({"op": "delete"})), Ok(Op::Delete)));
        assert!(matches!(
            op(&json!({"op": "patch", "old": "a", "new": ""})),
            Ok(Op::Patch { old, new }) if old == "a" && new.is_empty()
        ));
        assert!(op(&json!({"op": "patch", "old": "a"})).is_err());
        assert!(op(&json!({"op": "move"}))
            .unwrap_err()
            .contains("unknown op"));
        assert!(op(&json!({"op": 3})).is_err());
    }

    #[test]
    fn tool_edits_a_file() {
        let dir = crate::test_support::TempDir::new("mcp-edit");
        let file = dir.join("a.py");
        std::fs::write(&file, "def f():\n    return 1\n").unwrap();
        let target = format!("{}::f", file.display());
        let out = edit_tool(&json!({
            "target": target, "op": "replace", "text": "def f():\n    return 2\n", "dry_run": true
        }))
        .unwrap();
        assert!(out.contains("return 2"), "{out}");
        let err = edit_tool(&json!({"target": target, "op": "replace", "text": "def f(:\n"}))
            .unwrap_err();
        assert!(err.contains("syntax error"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "def f():\n    return 1\n"
        );
    }

    #[test]
    fn tool_patches_with_drift() {
        let dir = crate::test_support::TempDir::new("mcp-patch");
        let file = dir.join("a.go");
        let src = "package p\n\nfunc F() int {\n\tx := 1\n\treturn x\n}\n";
        std::fs::write(&file, src).unwrap();
        let target = format!("{}::F", file.display());
        let out = edit_tool(&json!({
            "target": target, "op": "patch", "old": "    x := 1", "new": "    x := 2"
        }))
        .unwrap();
        assert!(out.starts_with("patched"), "{out}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "package p\n\nfunc F() int {\n\tx := 2\n\treturn x\n}\n"
        );
        let err = edit_tool(&json!({"target": target, "op": "patch", "old": "x", "new": "y"}))
            .unwrap_err();
        assert!(err.contains("places"), "{err}");
    }
}

/// Generated calls against a model of the documented arguments that shares
/// no code with [`op`].
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        strategy::ValueTree,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::path::Path;
    use std::{fs, io::Write, process::Command};

    /// 256 cases unless `PROPTEST_CASES` is set, which may also lower it.
    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: if std::env::var_os("PROPTEST_CASES").is_some() {
                env.cases
            } else {
                256
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// `beta` uses `alpha`, so a rename shows whether it was file-wide.
    const SRC: &str = "def alpha():\n    return 1\n\n\ndef beta():\n    return alpha()\n";

    /// Each op and the string arguments it needs.
    const NEEDS: [(&str, &[&str]); 6] = [
        ("replace", &["text"]),
        ("insert_after", &["text"]),
        ("insert_before", &["text"]),
        ("delete", &[]),
        ("rename", &["new_name"]),
        ("patch", &["old", "new"]),
    ];

    // --- generator ------------------------------------------------------------

    /// Text for `key`: usually usable there, otherwise anything.
    fn text(key: &str) -> impl Strategy<Value = String> {
        let usable: &[&str] = match key {
            "text" => &[
                "def gamma():\n    return 2\n",
                "def alpha():\n    return 2",
                "# é\n",
            ],
            "old" => &["return 1", "    return 1", "def alpha():\n    return 1"],
            "new" => &["return 2", "    return 2", "return 'é'", ""],
            _ => &["gamma", "delta_2"],
        };
        let odd = select(vec![
            "",
            " \n\t",
            "return 1",
            "gamma",
            "def gamma():\r\n    return 2\r\n",
            "a\0b",
            "日本語\n🦀",
            "def f(:\n",
            "`text`\n\"\\",
        ]);
        prop_oneof![
            6 => select(usable.to_vec()).prop_map(str::to_string),
            2 => odd.prop_map(str::to_string),
            1 => "\\PC{0,8}",
        ]
    }

    fn wrong() -> impl Strategy<Value = Value> {
        select(vec![
            Value::Null,
            json!(true),
            json!(0),
            json!(1.5),
            json!([]),
            json!(["return 1"]),
            json!({"text": "return 1"}),
        ])
    }

    /// An argument that is absent in `none` of 20 cases and good in `good`.
    fn arg(key: &'static str, good: u32, none: u32) -> BoxedStrategy<Option<Value>> {
        let good_value = match key {
            "file_wide" | "dry_run" | "json" | "force" => {
                any::<bool>().prop_map(Value::from).boxed()
            }
            _ => text(key).prop_map(Value::from).boxed(),
        };
        prop_oneof![
            good => good_value.prop_map(Some),
            none => Just(None),
            20 - good - none => prop_oneof![
                3 => wrong(),
                1 => text(key).prop_map(Value::from),
            ].prop_map(Some),
        ]
        .boxed()
    }

    fn ops() -> impl Strategy<Value = Option<Value>> {
        let near = [
            "Replace",
            "insert-after",
            " delete",
            "insert_",
            "remove",
            "",
            "é\0\n",
        ];
        prop_oneof![
            16 => select(NEEDS.to_vec()).prop_map(|(name, _)| Some(json!(name))),
            2 => select(near.to_vec()).prop_map(|name| Some(json!(name))),
            1 => wrong().prop_map(Some),
            1 => Just(None),
        ]
    }

    /// `@` stands for the case's directory ([`at`]). Only listed targets: a
    /// free-form one could name a real file.
    fn targets() -> impl Strategy<Value = Option<Value>> {
        let bad = [
            "",
            "@/a.py",
            "::alpha",
            "@/a.py::nope",
            "@/no.py::alpha",
            "@/a\0.py::alpha",
        ];
        prop_oneof![
            17 => Just(Some(json!("@/a.py::alpha"))),
            2 => select(bad.to_vec()).prop_map(|t| Some(json!(t))),
            1 => prop::option::of(wrong()),
        ]
    }

    fn calls() -> impl Strategy<Value = Value> {
        const KEYS: [&str; 9] = [
            "text",
            "old",
            "new",
            "new_name",
            "file_wide",
            "dry_run",
            "json",
            "force",
            "bogus",
        ];
        let whole = ops().prop_flat_map(|op| {
            let needs = NEEDS
                .iter()
                .find(|(name, _)| op == Some(json!(name)))
                .map_or(&[][..], |(_, needs)| needs);
            let args = KEYS.map(|key| {
                if needs.contains(&key) {
                    arg(key, 17, 1)
                } else if matches!(key, "file_wide" | "dry_run" | "json" | "force") {
                    arg(key, 6, 13)
                } else {
                    arg(key, 3, 16)
                }
            });
            (targets(), Just(op), args)
        });
        (whole, 0u8..24, any::<Index>(), any::<Index>()).prop_map(
            |((target, op, args), mutation, which, len)| {
                let mut map: serde_json::Map<String, Value> = [("target", target), ("op", op)]
                    .into_iter()
                    .chain(KEYS.into_iter().zip(args))
                    .filter_map(|(key, value)| Some((key.to_string(), value?)))
                    .collect();
                let keys: Vec<String> = map.keys().cloned().collect();
                match mutation {
                    0 => {
                        let garbage = [json!(null), json!([map]), json!("op"), json!(7)];
                        return which.get(&garbage).clone();
                    }
                    1 | 2 if !keys.is_empty() => {
                        map.remove(which.get(&keys));
                    }
                    3 if !keys.is_empty() => {
                        let key = which.get(&keys);
                        if let (true, Some(Value::String(s))) = (key != "target", map.get_mut(key))
                        {
                            let keep = len.index(s.chars().count() + 1);
                            *s = s.chars().take(keep).collect();
                        }
                    }
                    _ => {}
                }
                Value::Object(map)
            },
        )
    }

    /// The call with its target in `dir`.
    fn at(dir: &Path, args: &Value) -> Value {
        let mut args = args.clone();
        if let Some(Value::String(t)) = args.get_mut("target") {
            if let Some(rest) = t.strip_prefix('@') {
                *t = format!("{}{rest}", dir.display());
            }
        }
        args
    }

    // --- model ----------------------------------------------------------------

    /// The argument, with null as absent.
    fn given<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
        args.get(key).filter(|v| !v.is_null())
    }

    fn bad_flag(args: &Value, key: &str) -> bool {
        given(args, key).is_some_and(|v| !v.is_boolean())
    }

    /// The op the arguments name, or every argument that is wrong for it.
    /// Arguments the op doesn't use don't matter.
    fn want(args: &Value) -> Result<Op, Vec<&'static str>> {
        let name = given(args, "op").and_then(Value::as_str);
        let Some((name, needs)) = NEEDS.into_iter().find(|(n, _)| Some(*n) == name) else {
            return Err(vec!["op"]);
        };
        let mut bad: Vec<&str> = needs
            .iter()
            .copied()
            .filter(|key| !args[*key].is_string())
            .collect();
        if name == "rename" && bad_flag(args, "file_wide") {
            bad.push("file_wide");
        }
        if !bad.is_empty() {
            return Err(bad);
        }
        let s = |key: &str| args[key].as_str().unwrap().to_string();
        Ok(match name {
            "replace" => Op::Replace(s("text")),
            "insert_after" => Op::InsertAfter(s("text")),
            "insert_before" => Op::InsertBefore(s("text")),
            "delete" => Op::Delete,
            "rename" => Op::Rename {
                new: s("new_name"),
                file_wide: args["file_wide"] == json!(true),
            },
            _ => Op::Patch {
                old: s("old"),
                new: s("new"),
            },
        })
    }

    /// [`want`] for the whole tool, which also reads the common arguments.
    fn want_call(args: &Value) -> Result<Op, Vec<&'static str>> {
        let mut bad = Vec::new();
        if !given(args, "target").is_some_and(Value::is_string) {
            bad.push("target");
        }
        bad.extend(
            ["dry_run", "json", "force"]
                .into_iter()
                .filter(|key| bad_flag(args, key)),
        );
        match want(args) {
            Ok(op) if bad.is_empty() => Ok(op),
            Ok(_) => Err(bad),
            Err(more) => {
                bad.extend(more);
                Err(bad)
            }
        }
    }

    fn same(a: &Op, b: &Op) -> bool {
        match (a, b) {
            (Op::Replace(a), Op::Replace(b))
            | (Op::InsertAfter(a), Op::InsertAfter(b))
            | (Op::InsertBefore(a), Op::InsertBefore(b)) => a == b,
            (Op::Delete, Op::Delete) => true,
            (
                Op::Rename { new, file_wide },
                Op::Rename {
                    new: new_b,
                    file_wide: wide_b,
                },
            ) => new == new_b && file_wide == wide_b,
            (Op::Patch { old, new }, Op::Patch { old: o, new: n }) => old == o && new == n,
            _ => false,
        }
    }

    /// Whether `err` names one of the `bad` arguments. An unknown op is
    /// named by its value.
    fn names(err: &str, bad: &[&str], args: &Value) -> bool {
        let unknown = || {
            args["op"]
                .as_str()
                .is_some_and(|op| err.starts_with(&format!("unknown op `{op}`")))
        };
        bad.iter().any(|key| err.starts_with(&format!("`{key}` ")))
            || (bad.contains(&"op") && unknown())
    }

    /// Validates against [`edit_schema`], with the keywords it uses.
    fn allows(args: &Value) -> bool {
        let schema = edit_schema();
        let required = schema["required"].as_array().unwrap();
        args.is_object()
            && required
                .iter()
                .all(|key| args.get(key.as_str().unwrap()).is_some())
            && schema["properties"]
                .as_object()
                .unwrap()
                .iter()
                .all(|(key, rule)| {
                    assert_eq!(rule["type"], "string", "teach `allows` this type");
                    let listed = |v| match rule["enum"].as_array() {
                        Some(names) => names.contains(v),
                        None => true,
                    };
                    match args.get(key) {
                        Some(v) => v.is_string() && listed(v),
                        None => true,
                    }
                })
    }

    // --- reach ----------------------------------------------------------------

    /// `n` must be at least `min` per 256 cases, so no property holds just
    /// because the generator stopped reaching it. Short runs are too noisy.
    fn reached(what: &str, n: u32, min: u32) {
        let cases = config().cases;
        assert!(
            cases < 64 || u64::from(n) * 256 >= u64::from(min) * u64::from(cases),
            "{what}: only {n} of {cases} cases"
        );
    }

    fn bump(n: &Cell<u32>) {
        n.set(n.get() + 1);
    }

    fn check(test: impl Fn(Value) -> Result<(), TestCaseError>) {
        TestRunner::new(config())
            .run(&calls(), test)
            .unwrap_or_else(|e| panic!("{e}"));
    }

    // --- properties -----------------------------------------------------------

    #[test]
    fn op_builds_what_the_arguments_name() {
        let built: [Cell<u32>; 6] = Default::default();
        let [refused, allowed, incomplete] = <[Cell<u32>; 3]>::default();
        check(|args| {
            let got = op(&args);
            match (&got, want(&args)) {
                (Ok(got), Ok(want)) => {
                    prop_assert!(same(got, &want), "{args}: {got:?}, not {want:?}");
                    let i = NEEDS.iter().position(|(n, _)| args["op"] == *n).unwrap();
                    bump(&built[i]);
                }
                (Err(e), Err(bad)) => {
                    prop_assert!(names(e, &bad, &args), "{args}: {e:?} names none of {bad:?}");
                    bump(&refused);
                }
                (got, want) => prop_assert!(false, "{args}: {got:?}, not {want:?}"),
            }
            // The schema can't say which op needs what, or that `file_wide`
            // is a boolean; past that, what it allows must be accepted.
            let needs = NEEDS.iter().find(|(n, _)| args["op"] == *n);
            if allows(&args)
                && needs.is_some_and(|(_, keys)| keys.iter().all(|k| args.get(k).is_some()))
                && !bad_flag(&args, "file_wide")
            {
                prop_assert!(got.is_ok(), "the schema allows {args}: {got:?}");
                bump(&allowed);
            }
            let required = edit_schema()["required"].clone();
            let missing = |key: &Value| given(&args, key.as_str().unwrap()).is_none();
            if required.as_array().unwrap().iter().any(missing) {
                // Refused before the target is opened, so `@` can stay.
                let bad = want_call(&args).expect_err("a required argument is missing");
                let got = edit_tool(&args);
                prop_assert!(
                    got.as_ref().is_err_and(|e| names(e, &bad, &args)),
                    "{args}: {got:?} names none of {bad:?}"
                );
                bump(&incomplete);
            }
            Ok(())
        });
        for ((name, _), n) in NEEDS.iter().zip(&built) {
            reached(name, n.get(), 10);
        }
        reached("refused", refused.get(), 45);
        reached("allowed by the schema", allowed.get(), 65);
        reached("required argument missing", incomplete.get(), 20);
    }

    #[test]
    fn schema_and_op_agree() {
        let schema = edit_schema();
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["required"], json!(["target", "op"]));
        let mut listed: Vec<&str> = schema["properties"]["op"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let mut known = NEEDS.map(|(name, _)| name);
        listed.sort_unstable();
        known.sort_unstable();
        assert_eq!(listed, known);
        for (name, needs) in NEEDS {
            let mut args = json!({"target": "a.py::alpha", "op": name});
            for key in needs {
                assert_eq!(schema["properties"][key]["type"], "string", "{key}");
                args[key] = json!("x");
            }
            assert!(allows(&args), "{args}");
            let got = op(&args).unwrap_or_else(|e| panic!("{args}: {e}"));
            assert!(same(&got, &want(&args).unwrap()), "{args}: {got:?}");
            // The schema can't express needs per op, so it still allows these.
            for key in needs {
                let mut args = args.clone();
                args.as_object_mut().unwrap().remove(*key);
                let err = op(&args).unwrap_err();
                assert!(names(&err, &[key], &args), "{args}: {err}");
            }
        }
    }

    #[test]
    fn edits_exactly_as_asked_or_not_at_all() {
        let dir = TempDir::new("prop-mcp-edit");
        let twin = dir.join("twin");
        fs::create_dir(&twin).unwrap();
        let [refused, failed, changed, dry] = <[Cell<u32>; 4]>::default();
        check(|args| {
            for d in [dir.path(), &twin] {
                fs::write(d.join("a.py"), SRC).unwrap();
            }
            let read = |d: &Path| fs::read(d.join("a.py")).unwrap();
            let got = edit_tool(&at(&dir, &args));
            let after = read(&dir);
            let want = match want_call(&args) {
                Ok(op) => op,
                Err(bad) => {
                    prop_assert!(
                        got.as_ref().is_err_and(|e| names(e, &bad, &args)),
                        "{args}: {got:?} names none of {bad:?}"
                    );
                    prop_assert!(after == SRC.as_bytes(), "{args}: refused, but wrote");
                    bump(&refused);
                    return Ok(());
                }
            };
            let flag = |key: &str| args[key] == json!(true);
            let dry_run = flag("dry_run");
            // A dry run writes nothing, so it can use the same path and must
            // then print the same text; a real edit goes to the twin.
            let place = if dry_run { dir.path() } else { &twin };
            let common = CommonArgs {
                target: at(place, &args)["target"].as_str().unwrap().to_string(),
                dry_run,
                json: flag("json"),
                force: flag("force"),
                no_claim: true,
                agent: None,
            };
            let model = edit_cmd::edit(&common, &want)
                .ok()
                .filter(|o| o.code == 0)
                .map(|o| o.out);
            prop_assert_eq!(got.is_ok(), model.is_some(), "{}: {:?}", args, got);
            prop_assert!(after == read(&twin), "{args}: not the edit asked for");
            let Ok(out) = got else {
                prop_assert!(after == SRC.as_bytes(), "{args}: failed, but wrote");
                bump(&failed);
                return Ok(());
            };
            if flag("json") {
                let v: Value = serde_json::from_str(&out).unwrap();
                prop_assert_eq!(&v["written"], &json!(!dry_run), "{}", args);
            }
            if dry_run {
                prop_assert!(after == SRC.as_bytes(), "{args}: dry run, but wrote");
                prop_assert_eq!(Some(out), model, "{}", args);
                bump(&dry);
            } else if after != SRC.as_bytes() {
                bump(&changed);
            }
            Ok(())
        });
        reached("refused arguments", refused.get(), 60);
        reached("good arguments, failed edit", failed.get(), 20);
        reached("changed file", changed.get(), 35);
        reached("dry run", dry.get(), 6);
    }

    /// Set for [`child`].
    const CHILD: &str = "YONK_MCP_EDIT_CHILD";
    /// Printed before the server's own output, after libtest's.
    const MARKER: &str = "\n@@yonk-mcp-edit-child@@\n";

    /// Not a test of its own: with `YONK_MCP_EDIT_CHILD` set, this process is
    /// `yonk mcp`. A unit test has no `CARGO_BIN_EXE_yonk`.
    #[test]
    fn child() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        print!("{MARKER}");
        let result = crate::mcp::run(crate::mcp::McpArgs { repo: None });
        let _ = std::io::stdout().flush();
        std::process::exit(result.is_err().into());
    }

    /// The same calls through the real server, all in one session.
    #[test]
    fn server_marks_errors() {
        let dir = TempDir::new("prop-mcp-edit-server");
        let place = |i: usize| dir.join(i.to_string());
        let mut runner = TestRunner::new(config());
        let calls: Vec<Value> = (0..config().cases)
            .map(|_| calls().new_tree(&mut runner).unwrap().current())
            .collect();
        let mut input = String::new();
        for (i, args) in calls.iter().enumerate() {
            fs::create_dir(place(i)).unwrap();
            fs::write(place(i).join("a.py"), SRC).unwrap();
            let request = json!({
                "jsonrpc": "2.0", "id": i, "method": "tools/call",
                "params": { "name": "yonk_edit", "arguments": at(&place(i), args) },
            });
            input.push_str(&format!("{request}\n"));
        }
        // A file, not a pipe: writing a pipe while the server answers can deadlock.
        let stdin = dir.join("stdin");
        fs::write(&stdin, input).unwrap();
        let done = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "mcp_edit::property::child", "--nocapture"])
            .env(CHILD, "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", dir.path())
            .current_dir(&dir)
            .stdin(fs::File::open(&stdin).unwrap())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&done.stderr);
        assert!(
            done.status.success() && !err.contains("panicked at"),
            "{:?}\n{err}",
            done.status
        );
        let out = String::from_utf8(done.stdout).unwrap();
        let (_, out) = out.split_once(MARKER).expect("the child ran");
        let answers: Vec<Value> = out
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(answers.len(), calls.len());
        let (mut errors, mut edits) = (0, 0);
        for (i, (args, answer)) in calls.iter().zip(&answers).enumerate() {
            assert_eq!(answer["id"], json!(i), "{answer}");
            let text = answer["result"]["content"][0]["text"].as_str().unwrap();
            let bad = want_call(args).err();
            if answer["result"]["isError"].as_bool().unwrap() {
                errors += 1;
                if let Some(bad) = bad {
                    assert!(names(text, &bad, args), "{args}: {text} for {bad:?}");
                }
                let after = fs::read(place(i).join("a.py")).unwrap();
                assert!(after == SRC.as_bytes(), "{args}: an error, but wrote");
            } else {
                edits += 1;
                assert!(bad.is_none(), "{args}: accepted a bad {bad:?}: {text}");
            }
        }
        reached("isError: true", errors, 75);
        reached("isError: false", edits, 50);
    }
}
