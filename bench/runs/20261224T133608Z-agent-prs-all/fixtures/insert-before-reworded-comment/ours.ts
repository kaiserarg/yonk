export function tagModeArgs(userClaudeArgs: string, tools: string[]): string {
  let claudeArgs = ` --allowedTools "${tools.join(",")}"`;

  // Append user's claude_args (which may have more --mcp-config flags, or another
  // --permission-mode, where the last one wins)
  if (userClaudeArgs) {
    claudeArgs += ` ${userClaudeArgs}`;
  }
  return claudeArgs;
}
