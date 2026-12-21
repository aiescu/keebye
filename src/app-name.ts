const KNOWN_APPS: Record<string, string> = {
  "com.tinyspeck.slackmacgap": "Slack", "com.microsoft.vscode": "VS Code", "com.googlecode.iterm2": "iTerm2",
  "com.apple.terminal": "Terminal", "com.google.chrome": "Chrome", "com.apple.mobilesms": "Messages",
  "com.todesktop.230313mixjtzuk3": "Cursor", "dev.warp.warp-stable": "Warp", "com.mitchellh.ghostty": "Ghostty",
  "com.anthropic.claudefordesktop": "Claude", "com.openai.chat": "ChatGPT", "notion.id": "Notion",
};

/** A short, readable app name for a macOS bundle id. */
export function appName(bundle: string): string {
  const id = bundle.trim();
  if (!id) return "";
  const known = KNOWN_APPS[id.toLowerCase()];
  if (known) return known;
  const last = (id.split(".").pop() ?? id).replace(/[-_]+/g, " ").trim();
  return last ? last[0].toLocaleUpperCase() + last.slice(1) : id;
}
