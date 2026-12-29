//! MCP tool `headsup` (bead yonk-dff.28.6, epic yonk-dff.28): harnesses
//! without hooks pull this agent's heads-up notes through MCP.
//!
//! The tool runs `yonk headsup --json` ([`crate::headsup_cmd`]) as a child,
//! through the server's [`run_self`], so it returns exactly what the command
//! prints: the pending notes, marked delivered unless `peek` is true, or,
//! with `impact: "<path>::<entity>"`, the other worktrees and branches whose
//! own code uses that entity. The agent id resolves as for the command
//! (`agent`, else `$YONK_AGENT_ID`, `$YONK_AGENT`, the worktree's
//! `yonk.agent`, else the worktree path).

use serde_json::{json, Value};

use crate::mcp::{run_self, Tool};

type ToolResult = std::result::Result<String, String>;

/// The heads-up tool, appended to the MCP registry.
pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "headsup",
        description: DESCRIPTION,
        input_schema: schema,
        handler: headsup_tool,
    }]
}

// Loaded into every session, so keep it short: the whole `tools/list` must fit
// the budget (`mcp::tests::tools_list_fits_the_footprint_budget`).
// `peek` keeps the notes pending; `impact` takes `<path>::<entity>`
// (`docs/mcp.md`).
const DESCRIPTION: &str = "Call it at task start: notes on functions you call that other agents changed; impact=`<path>::<entity>` before a change.";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "peek": { "type": "boolean" },
            "impact": { "type": "string" }
        }
    })
}

/// The `yonk` arguments for a call: `headsup --json`, plus `--peek`,
/// `--impact=<target>` or `--agent=<id>` (the `=` forms, so a value that
/// starts with `-` stays a value).
fn argv(args: &Value) -> Result<Vec<String>, String> {
    if !(args.is_object() || args.is_null()) {
        return Err("arguments must be an object".to_string());
    }
    let peek = match args.get("peek") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`peek` must be a boolean".to_string()),
    };
    let impact = str_arg(args, "impact")?;
    let agent = str_arg(args, "agent")?;
    let mut argv = vec!["headsup".to_string(), "--json".to_string()];
    match (peek, impact) {
        (true, Some(_)) => return Err("give `peek` or `impact`, not both".to_string()),
        (true, None) => argv.push("--peek".to_string()),
        (false, Some(t)) => {
            if !t.contains("::") {
                return Err(format!("`impact` takes `<path>::<entity>`, got {t:?}"));
            }
            argv.push(format!("--impact={t}"));
        }
        (false, None) => {}
    }
    if let Some(a) = agent {
        argv.push(format!("--agent={a}"));
    }
    Ok(argv)
}

fn headsup_tool(args: &Value) -> ToolResult {
    let argv = argv(args)?;
    let out = run_self(&argv, None)?;
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(out.error_text())
    }
}

/// A non-empty, trimmed string argument, or `None` when absent, null or blank.
fn str_arg(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let s = s.trim();
            Ok((!s.is_empty()).then(|| s.to_string()))
        }
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_map_to_the_command_line() {
        let cases: &[(Value, &[&str])] = &[
            (json!({}), &["headsup", "--json"]),
            (Value::Null, &["headsup", "--json"]),
            (json!({ "peek": false }), &["headsup", "--json"]),
            (json!({ "peek": true }), &["headsup", "--json", "--peek"]),
            (
                json!({ "impact": " src/a.ts::f " }),
                &["headsup", "--json", "--impact=src/a.ts::f"],
            ),
            (
                json!({ "impact": "-x.ts::f" }),
                &["headsup", "--json", "--impact=-x.ts::f"],
            ),
            (
                json!({ "peek": true, "agent": "b" }),
                &["headsup", "--json", "--peek", "--agent=b"],
            ),
            (json!({ "agent": "" }), &["headsup", "--json"]),
        ];
        for (args, want) in cases {
            assert_eq!(argv(args).unwrap(), *want, "{args}");
        }
    }

    /// Bad arguments are tool errors, never panics, and run nothing.
    #[test]
    fn bad_arguments_are_errors() {
        for args in [
            json!({ "peek": "yes" }),
            json!({ "impact": 3 }),
            json!({ "impact": "no-separator" }),
            json!({ "peek": true, "impact": "a.ts::f" }),
            json!({ "agent": [] }),
            json!([1]),
        ] {
            assert!(argv(&args).is_err(), "{args}");
            assert!(headsup_tool(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn listed_with_a_short_description() {
        let tools = tools();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "headsup");
        assert!(tools[0].description.chars().count() < 300);
        assert!(tools[0].description.contains("Call it at task start"));
        assert!(tools[0].description.contains("impact"));
        let schema = (tools[0].input_schema)();
        assert_eq!(schema["properties"]["peek"]["type"], "boolean");
        assert_eq!(schema["properties"]["impact"]["type"], "string");
    }
}
