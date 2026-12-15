//! MCP tools for the token-lean views: `yonk_outline`, `yonk_show` and
//! `yonk_blame`. Bead yonk-5ns.16.
//!
//! Each tool builds the command's own argument struct and calls the same
//! code the CLI runs ([`outline::output`], [`show::show`],
//! [`blame::output`]), so a tool returns exactly what the command prints.
//! Paths are relative to the server's working directory (the repository,
//! or `yonk mcp --repo <dir>`). Failures, such as a missing or ambiguous
//! entity, come back as tool errors (`isError: true`). Schemas: `docs/mcp.md`.

use serde_json::{json, Value};

use crate::blame::{self, BlameArgs};
use crate::mcp::Tool;
use crate::outline::{self, OutlineArgs};
use crate::show::{self, ShowArgs};

type ToolResult = std::result::Result<String, String>;

/// The view tools, appended to the MCP registry.
pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "yonk_outline",
            description: OUTLINE_DESCRIPTION,
            input_schema: outline_schema,
            handler: outline_tool,
        },
        Tool {
            name: "yonk_show",
            description: SHOW_DESCRIPTION,
            input_schema: show_schema,
            handler: show_tool,
        },
        Tool {
            name: "yonk_blame",
            description: BLAME_DESCRIPTION,
            input_schema: blame_schema,
            handler: blame_tool,
        },
    ]
}

// One short sentence each, and only the main arguments in the schemas: tool
// definitions load into every session (budget in `mcp::tests`). `rev`,
// `json`, `with_callers` and `limit` still work, as `docs/mcp.md` documents.

const OUTLINE_DESCRIPTION: &str = "List files' entities and line ranges.";

const SHOW_DESCRIPTION: &str = "Return one entity's source (`<path>::<name>`).";

const BLAME_DESCRIPTION: &str = "List the commits that changed one entity.";

fn outline_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "paths": { "type": "array", "items": { "type": "string" } } },
        "required": ["paths"]
    })
}

fn show_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "target": { "type": "string" } },
        "required": ["target"]
    })
}

fn blame_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "target": { "type": "string" } },
        "required": ["target"]
    })
}

fn outline_tool(args: &Value) -> ToolResult {
    let paths = match args.get("paths") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or("`paths` must be an array of strings")?,
        Some(Value::String(s)) => vec![s.clone()],
        _ => return Err("`paths` is required: an array of file paths".to_string()),
    };
    if paths.is_empty() {
        return Err("`paths` is empty: pass at least one file".to_string());
    }
    let args = OutlineArgs {
        paths,
        rev: str_arg(args, "rev")?,
        json: bool_arg(args, "json")?,
    };
    outline::output(&args).map_err(|e| format!("{e:#}"))
}

fn show_tool(args: &Value) -> ToolResult {
    let args = ShowArgs {
        target: target(args)?,
        rev: str_arg(args, "rev")?,
        json: bool_arg(args, "json")?,
        with_callers: bool_arg(args, "with_callers")?,
    };
    match show::show(&args) {
        Ok(shown) if shown.code == 0 => Ok(shown.out),
        Ok(shown) => Err(shown.out.trim_end().to_string()),
        Err(e) => Err(format!("yonk show: {e:#}")),
    }
}

fn blame_tool(args: &Value) -> ToolResult {
    let limit = match args.get("limit") {
        None | Some(Value::Null) => 5,
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("`limit` must be a positive integer")?,
    };
    let args = BlameArgs {
        target: target(args)?,
        limit,
        json: bool_arg(args, "json")?,
    };
    blame::output(&args).map_err(|e| format!("yonk blame: {e:#}"))
}

fn target(args: &Value) -> Result<String, String> {
    str_arg(args, "target")?
        .filter(|t| !t.is_empty())
        .ok_or_else(|| "`target` is required: `<path>::<name>`".to_string())
}

fn str_arg(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Bad arguments are tool errors, never panics.
    #[test]
    fn bad_arguments_are_errors() {
        type Handler = fn(&Value) -> ToolResult;
        let cases: &[(Handler, Value)] = &[
            (outline_tool, json!({})),
            (outline_tool, json!({ "paths": [] })),
            (outline_tool, json!({ "paths": [1] })),
            (outline_tool, json!({ "paths": ["a.ts"], "json": "yes" })),
            (show_tool, json!({})),
            (show_tool, json!({ "target": 3 })),
            (show_tool, json!({ "target": "no-separator" })),
            (blame_tool, json!({ "target": "a.ts::f", "limit": 0 })),
            (blame_tool, json!({ "target": "a.ts::f", "limit": "x" })),
            (blame_tool, json!({ "limit": 2 })),
        ];
        for (tool, args) in cases {
            assert!(tool(args).is_err(), "{args}");
        }
    }

    #[test]
    fn schemas_require_their_main_argument() {
        for (tool, key) in tools().iter().zip(["paths", "target", "target"]) {
            let schema = (tool.input_schema)();
            assert_eq!(schema["type"], "object", "{}", tool.name);
            assert_eq!(schema["required"], json!([key]), "{}", tool.name);
            assert!(schema["properties"][key].is_object(), "{}", tool.name);
        }
    }
}
