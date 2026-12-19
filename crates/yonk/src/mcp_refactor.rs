//! MCP tool `refactor`: the same operation as `yonk refactor`, for agents
//! (epic "yonk refactor"). The arguments are the operation in its trailer
//! form (`op`, `file`, `symbol`, `to` / `changes`) plus `dry_run`, `commit`
//! and `message`; `file` is relative to the server's working directory. The
//! result is the `yonk/refactor` JSON document `yonk refactor --json`
//! prints; a refused refactor returns the same document as a tool error.

use serde_json::{json, Map, Value};
use yonk_core::refactor::Op;

use crate::mcp::Tool;
use crate::refactor_cmd::{self, Options};

type ToolResult = std::result::Result<String, String>;

/// The refactor tool, appended to the MCP registry.
pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "refactor",
        description: DESCRIPTION,
        input_schema: schema,
        handler: refactor_tool,
    }]
}

// One short sentence, and only the main arguments in the schema: tool
// definitions load into every session (budget in `mcp::tests`). `commit`
// `message` and `dry_run` still work; the `changes` forms and the trailer live in `docs/mcp.md` and
// in the error a malformed call gets.
const DESCRIPTION: &str =
    "Rename a function or change its parameters at every caller; commit its Yonk-Refactor line.";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "op": { "type": "string", "enum": ["rename", "signature"] },
            "file": { "type": "string" },
            "symbol": { "type": "string" },
            "to": { "type": "string" },
            "changes": { "type": "array" }
        },
        "required": ["op", "file", "symbol"]
    })
}

fn refactor_tool(args: &Value) -> ToolResult {
    let obj = args
        .as_object()
        .ok_or("arguments must be an object: {op, file, symbol, ...}")?;
    let dry_run = bool_arg(obj, "dry_run")?;
    let commit = bool_arg(obj, "commit")?;
    let message = match obj.get("message") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err("`message` must be a string".into()),
    };
    if dry_run && commit {
        return Err("`dry_run` and `commit` can't both be true".into());
    }
    if message.is_some() && !commit {
        return Err("`message` needs `commit: true`".into());
    }
    let op = parse_op(obj)?;
    let cwd = std::env::current_dir().map_err(|e| format!("reading the current directory: {e}"))?;
    let (root, prefix) = refactor_cmd::locate(&cwd).map_err(|e| format!("{e:#}"))?;
    let file = refactor_cmd::repo_relative(&prefix, op.file())?;
    let op = with_file(op, file);
    let opts = Options {
        dry_run,
        commit,
        message,
    };
    let outcome =
        refactor_cmd::execute(&root, &op, &opts).map_err(|e| format!("yonk refactor: {e:#}"))?;
    let doc = refactor_cmd::doc(&outcome, dry_run).to_string();
    if outcome.ok() {
        Ok(doc)
    } else {
        Err(doc)
    }
}

/// The operation from the tool arguments (its trailer form; other keys ignored).
fn parse_op(obj: &Map<String, Value>) -> Result<Op, String> {
    let mut fields = Map::new();
    for key in ["op", "file", "symbol", "to", "changes"] {
        if let Some(v) = obj.get(key).filter(|v| !v.is_null()) {
            fields.insert(key.to_string(), v.clone());
        }
    }
    serde_json::from_value(Value::Object(fields)).map_err(|e| {
        format!(
            "invalid refactor arguments: {e}; expected {{op: \"rename\", file, symbol, to}} or \
             {{op: \"signature\", file, symbol, changes}}, where changes are applied in order, \
             indexes from 0: {{change: \"add\", index, param, arg}} (param as declared, e.g. \
             \"ctx: Ctx\"; arg passed at every call), {{change: \"remove\", index}}, \
             {{change: \"move\", from, to}}"
        )
    })
}

fn with_file(mut op: Op, file: String) -> Op {
    match &mut op {
        Op::Rename { file: f, .. } | Op::Signature { file: f, .. } => *f = file,
    }
    op
}

fn bool_arg(obj: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::refactor::SigChange;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn parses_rename_and_signature() {
        assert_eq!(
            parse_op(&obj(json!({
                "op": "rename", "file": "src/lib.ts", "symbol": "foo", "to": "bar",
                "dry_run": true
            })))
            .unwrap(),
            Op::Rename {
                file: "src/lib.ts".into(),
                symbol: "foo".into(),
                to: "bar".into(),
                via: Vec::new(),
            }
        );
        let op = parse_op(&obj(json!({
            "op": "signature", "file": "a.py", "symbol": "run",
            "changes": [
                {"change": "add", "index": 0, "param": "ctx: Ctx", "arg": "Ctx()"},
                {"change": "remove", "index": 2},
                {"change": "move", "from": 1, "to": 0}
            ]
        })))
        .unwrap();
        assert_eq!(
            op,
            Op::Signature {
                file: "a.py".into(),
                symbol: "run".into(),
                changes: vec![
                    SigChange::Add {
                        index: 0,
                        param: "ctx: Ctx".into(),
                        arg: "Ctx()".into()
                    },
                    SigChange::Remove {
                        index: 2,
                        name: None
                    },
                    SigChange::Move { from: 1, to: 0 },
                ],
                via: Vec::new(),
            }
        );
    }

    #[test]
    fn bad_arguments_are_tool_errors() {
        for args in [
            json!("rename"),
            json!({"op": "rename", "file": "a.ts", "symbol": "f"}),
            json!({"op": "delete", "file": "a.ts", "symbol": "f"}),
            json!({"op": "rename", "file": "a.ts", "symbol": "f", "to": "g", "dry_run": "yes"}),
            json!({"op": "rename", "file": "a.ts", "symbol": "f", "to": "g",
                   "dry_run": true, "commit": true}),
            json!({"op": "rename", "file": "a.ts", "symbol": "f", "to": "g", "message": "m"}),
        ] {
            assert!(refactor_tool(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn registered_with_a_schema() {
        let t = &tools()[0];
        assert_eq!(t.name, "refactor");
        assert!(t.description.contains("Yonk-Refactor"));
        let s = (t.input_schema)();
        assert!(s["properties"]["dry_run"].is_null());
        assert_eq!(s["required"], json!(["op", "file", "symbol"]));
    }
}
