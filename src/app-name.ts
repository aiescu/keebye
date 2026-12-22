const KNOWN_APPS: Record<string, string> = {
  "com.keebye.app": "Keebye", "com.keebye.app.localtest": "Keebye Local",
  "com.keebye.app.preview": "Keebye Preview", "com.keebye.app.dev": "Keebye Dev",
  "com.tinyspeck.slackmacgap": "Slack", "com.microsoft.vscode": "VS Code", "com.googlecode.iterm2": "iTerm2",
  "com.apple.terminal": "Terminal", "com.google.chrome": "Chrome", "com.apple.mobilesms": "Messages",
  "com.todesktop.230313mixjtzuk3": "Cursor", "dev.warp.warp-stable": "Warp", "com.mitchellh.ghostty": "Ghostty",
  "com.anthropic.claudefordesktop": "Claude", "com.openai.chat": "ChatGPT", "com.openai.codex": "ChatGPT",
  "notion.id": "Notion", "com.apple.safari": "Safari",
  "com.apple.mail": "Mail", "com.apple.notes": "Notes", "com.apple.textedit": "TextEdit",
  "com.github.wez.wezterm": "WezTerm", "net.kovidgoyal.kitty": "kitty",
  "com.figma.desktop": "Figma", "company.thebrowser.browser": "Arc", "com.brave.browser": "Brave",
  "com.microsoft.edgemac": "Edge", "com.microsoft.teams2": "Teams", "us.zoom.xos": "Zoom",
  "com.raycast.macos": "Raycast", "com.apple.notificationcenterui": "Notification Center",
};
const WINDOWS_SHELLS: Record<string, string> = {
  cmd: "Command Prompt", powershell: "Windows PowerShell", pwsh: "PowerShell",
};

/** The name for a list of settings: an unknown bundle id stays whole, because its last word can be "Mac" or "Client". */
export const appTitle = (bundle: string): string =>
  /\.exe$/i.test(bundle.trim()) || typeof KNOWN_APPS[bundle.trim().toLowerCase()] === "string" ? appName(bundle) : bundle;

/** A short, readable app name for a macOS bundle id or Windows executable. */
export function appName(bundle: string): string {
  const id = bundle.trim();
  if (!id) return "";
  if (/\.exe$/i.test(id)) {
    const name = id.slice(0, -4).split(/[\\/]/).pop() || id;
    const shell = WINDOWS_SHELLS[name.toLowerCase()];
    return typeof shell === "string" ? shell : name;
  }
  const known = KNOWN_APPS[id.toLowerCase()];
  if (typeof known === "string") return known;
  const last = (id.split(".").pop() ?? id).replace(/[-_]+/g, " ").trim();
  return last ? last[0].toLocaleUpperCase() + last.slice(1) : id;
}
