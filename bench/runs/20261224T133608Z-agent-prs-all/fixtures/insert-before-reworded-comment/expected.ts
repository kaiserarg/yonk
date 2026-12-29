export function tagModeArgs(userClaudeArgs: string, tools: string[]): string {
  let claudeArgs = ` --allowedTools "${tools.join(",")}"`;

  // Deny the wrappers too: a deny of `git push` doesn't match the script that runs it.
  const deniedWrappers = parseDeniedWrappers(userClaudeArgs);
  if (deniedWrappers.length > 0) {
    claudeArgs += ` --disallowedTools "${deniedWrappers.join(",")}"`;
  }

  // Append user's claude_args (which may have more --mcp-config flags, or another
  // --permission-mode, where the last one wins)
  if (userClaudeArgs) {
    claudeArgs += ` ${userClaudeArgs}`;
  }
  return claudeArgs;
}
