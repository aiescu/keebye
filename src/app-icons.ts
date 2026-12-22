import { isWindows } from "./platform";
import type { Destination } from "./factory-route";
import type { TaskAgent } from "./settings-types";

// Keep asset selection local. A newer backend may advertise an unknown
// terminal or agent, but its label must never become a URL or HTML.
const targets = {
  "Keebye": "keebye", "Keebye Local": "keebye", "Keebye Preview": "keebye", "Keebye Dev": "keebye",
  "ChatGPT": "chatgpt", "Claude": "claude", "Messages": "messages",
  "Mail": "mail", "Notes": "notes", "TextEdit": "textedit", "Cursor": "cursor",
  "Chrome": "chrome", "Safari": "safari", "Slack": "slack", "Notion": "notion",
  "VS Code": "vscode", "Code": "vscode", "WindowsTerminal": "windows-terminal",
  "Terminal": "terminal", "iTerm2": "iterm", "Warp": "warp", "WezTerm": "wezterm",
  "kitty": "kitty", "Ghostty": "ghostty", "Alacritty": "alacritty",
  "Windows Terminal": "windows-terminal", "Command Prompt": "windows-terminal",
  "Windows PowerShell": "powershell", "PowerShell": "powershell",
  "Claude Code": "claude-code", "Codex": "codex", "Gemini CLI": "gemini",
  "opencode": "opencode", "Aider": "aider", "Amp": "amp", "Droid": "droid",
} as const;
type Icon = typeof targets[keyof typeof targets];
// Windows can report the same executable with different capitalization.
const files = new Map(Object.entries(targets).map(([name, file]) => [name.toLowerCase(), file]));

export function appIcon(name: Icon): HTMLImageElement {
  const img = document.createElement("img");
  img.className = "app-icon";
  img.alt = "";
  img.draggable = false;
  img.src = name === "keebye" ? new URL("../src-tauri/icons/128x128.png", import.meta.url).href
    : "/icons/apps/" + name + ".png";
  return img;
}

export function glyph(name: "terminal" | "code" | "content-copy" | "chat"): HTMLSpanElement {
  const icon = document.createElement("span");
  icon.className = "glyph g-" + name;
  icon.setAttribute("aria-hidden", "true");
  return icon;
}

export function terminalIcon(): HTMLImageElement {
  return appIcon(isWindows() ? "windows-terminal" : "terminal");
}

export function destinationIcon(dest: Destination, agent?: TaskAgent): HTMLImageElement {
  if (dest === "chatgpt" || dest === "claude") return appIcon(dest);
  if (agent === "claude") return appIcon("claude-code");
  if (agent === "codex") return appIcon("codex");
  return terminalIcon();
}

function knownIcon(name: string): HTMLImageElement | undefined {
  const file = files.get(name.toLowerCase());
  if (file) return appIcon(file);
}

export function targetIcon(name: string, kind: "terminal" | "agent"): HTMLElement {
  return knownIcon(name) ?? glyph(kind === "agent" ? "code" : "terminal");
}

export function appLabel(name: string): HTMLSpanElement {
  const label = document.createElement("span");
  const icon = knownIcon(name);
  if (icon) label.append(icon);
  label.append(name);
  return label;
}
