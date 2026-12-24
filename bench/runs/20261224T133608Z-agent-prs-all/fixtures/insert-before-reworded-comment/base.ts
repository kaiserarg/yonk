export function tagModeArgs(userClaudeArgs: string, tools: string[]): string {
  let claudeArgs = ` --allowedTools "${tools.join(",")}"`;

  // Append user's claude_args (which may have more --mcp-config flags)
  if (userClaudeArgs) {
    claudeArgs += ` ${userClaudeArgs}`;
  }
  return claudeArgs;
}
