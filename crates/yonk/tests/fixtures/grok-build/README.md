Grok Build `PreToolUse` payloads, in the shape Grok Build sends them
(confirmed in its source, github.com/xai-org/grok-build at 2bdd1d6a; sources
in `integrations/grok-build/README.md`). `@CWD@` and `@FILE@` are replaced by
the test (`integrations_hooks.rs`).

Each payload carries the camelCase keys plus Grok's snake_case copies
(`tool_name`, `tool_input`, `session_id`, ...; `hook_event_name` is
`PreToolUse` while `hookEventName` is `pre_tool_use`). The `truncated*.json`
payloads are what Grok sends for an input over 128 KiB: the input's JSON text,
cut short, as a string.
