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
        let dir = std::env::temp_dir().join(format!("yonk-mcp-edit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_patches_with_drift() {
        let dir = std::env::temp_dir().join(format!("yonk-mcp-patch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
