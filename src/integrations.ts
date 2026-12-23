// Integrations: what Keebye connects to, one category at a time. The switches
// here are the settings' own controls (settings.ts wires and renders them);
// this module adds what is around them: the category list, the Pro lock, the
// statuses, the terminals Terminal mode works in and the MCP setup commands.
//
// Pro features are never hidden. Without Pro a row keeps its title, says Pro,
// and offers "Unlock with Pro" where its switch would be; a setting that is
// still on keeps its switch beside the offer, so it can be turned off. A capability the
// backend does not report at all (an older build) leaves the row unlocked.
// While the online check of an existing plan is overdue, there is nothing to
// sell: the same buttons lead to that check in Account.

import { invoke } from "@tauri-apps/api/core";
import { write } from "./activation";
import { confirmCopied, copyShortcut, copyText } from "./copy";
import { isWindows } from "./custom-hotkey";
import { targetIcon, terminalIcon } from "./app-icons";
import { agentName, supportedTargets } from "./targets";

export type Capabilities = Record<string, boolean | undefined>;
export interface InstalledAgents { claude: boolean; codex: boolean }

const make = <K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
};

// Keep the app path a single literal argument. PowerShell treats smart
// apostrophes as delimiters too. Quote -- so script wrappers receive it.
function serverArgs(path: string, windows: boolean): string | null {
  if (typeof path !== "string" || /[\p{Cc}\u2028\u2029\u202a-\u202e\u2066-\u2069]/u.test(path)) return null;
  if (windows) {
    if (!/^(?:[a-z]:[\\/]|\\\\[^\\]+\\[^\\]+\\)/i.test(path) || /[\\/]$|"/.test(path)) return null;
    return "'--' '" + path.replace(/['\u2018-\u201b]/g, "$&$&") + "' mcp";
  }
  if (!path.startsWith("/") || path.endsWith("/")) return null;
  return "-- '" + path.replace(/'/g, "'\\''") + "' mcp";
}

export function createIntegrations(openPricing: () => void, openCheck: () => void) {
  let capabilities: Capabilities = {};
  let checkDue = false;
  let agents: InstalledAgents | null = null;

  const locked = (key: string | undefined): boolean => !!key && capabilities[key] === false;

  function render(): void {
    const terminalOn = (document.getElementById("terminal-mode") as HTMLInputElement | null)?.checked ?? false;
    for (const row of document.querySelectorAll<HTMLElement>(".int-row")) {
      const isLocked = locked(row.dataset.pro);
      row.dataset.locked = String(isLocked);
      const badge = row.querySelector<HTMLElement>(".pro-badge");
      const unlock = row.querySelector<HTMLElement>(".int-unlock");
      const toggle = row.querySelector<HTMLInputElement>("input.switch");
      const status = row.querySelector<HTMLElement>(".int-status");
      if (badge) badge.hidden = !isLocked;
      // The upsell stands where a switch would be; rows without one show the badge only.
      if (unlock) unlock.hidden = !isLocked || !toggle;
      // A locked setting that is still on keeps its switch, so it can be turned off.
      if (toggle) toggle.hidden = isLocked && !toggle.checked;
      if (!status) continue;
      let text = "";
      let state = "";
      if (row.dataset.agent) {
        if (agents) { const yes = agents[row.dataset.agent as keyof InstalledAgents] === true; text = yes ? "Installed" : "Not installed"; state = yes ? "on" : "off"; }
      } else if (toggle) {
        if (!isLocked) { text = toggle.checked ? "On" : "Off"; state = toggle.checked ? "on" : "off"; }
      } else if (row.dataset.follows === "terminal-mode" && !isLocked) {
        text = terminalOn ? "On" : "Off"; state = terminalOn ? "on" : "off";
      }
      status.textContent = text;
      status.dataset.state = state;
      status.hidden = text === "";
      status.dataset.hover = row.dataset.follows ? "Follows the Terminal mode switch above"
        : !row.dataset.agent ? "" : state === "on" ? "Keebye found this command on your computer" : "Keebye did not find this command on your computer";
    }
    for (const button of document.querySelectorAll(".int-unlock, #factory-unlock")) write(button, checkDue ? "Check Pro access" : "Unlock with Pro");
    const banner = document.getElementById("factory-locked");
    if (!banner) return;
    banner.hidden = !locked("aiFactory");
    banner.querySelector("h2")!.textContent = checkDue ? "Coding tasks are paused" : "Run a coding agent with Pro";
    banner.querySelector("p")!.textContent = checkDue
      ? "Keebye needs to check your Pro access online. You can still paste drafts into ChatGPT or Claude."
      : "Use an installed coding agent with Pro. You can paste drafts into ChatGPT or Claude on the free plan.";
  }

  function setCapabilities(next: Capabilities | null | undefined, overdue = false): void {
    capabilities = { ...(next ?? {}) };
    checkDue = overdue;
    render();
  }
  function setAgents(next: InstalledAgents | null): void { agents = next; render(); }

  function targetRow(name: string, kind: "terminal" | "agent"): HTMLLIElement {
    const row = make("li", "int-row compact");
    row.dataset.pro = "terminalMode";
    row.dataset.follows = "terminal-mode";
    const icon = make("span", "int-icon");
    icon.setAttribute("aria-hidden", "true");
    icon.append(targetIcon(name, kind));
    const copy = make("div", "int-copy");
    copy.append(make("span", "int-title", name));
    row.dataset.kind = kind;
    const badge = make("span", "pro-badge", "Pro"); badge.hidden = true; badge.dataset.hover = "Part of the paid Pro plan";
    row.append(icon, copy, badge, make("span", "int-status"));
    return row;
  }

  /** Terminals and coding agents from the backend; the list stays empty without it. */
  async function refreshTargets(): Promise<void> {
    const list = document.getElementById("int-targets");
    if (!list) return;
    const targets = await supportedTargets();
    const terminals = targets?.terminals ?? [];
    const agentIds = targets?.agents ?? [];
    list.replaceChildren(
      ...terminals.map(name => targetRow(name, "terminal")),
      ...agentIds.map(id => targetRow(agentName(id)!, "agent")),
    );
    list.hidden = list.childElementCount === 0;
    document.getElementById("int-targets-title")!.hidden = list.hidden;
    document.getElementById("int-targets-hint")!.hidden = list.hidden;
    render();
  }

  let commandState: "idle" | "loading" | "ready" = "idle";
  async function loadCommands(): Promise<void> {
    if (commandState !== "idle") return;
    commandState = "loading";
    const guide = document.getElementById("mcp-guide")!;
    const retry = document.getElementById("mcp-retry")!;
    const windows = isWindows();
    guide.textContent = "Finding this copy of Keebye…";
    const path = await invoke<string>("agent_tool_path").catch(() => "");
    if (!guide.isConnected) return;
    const args = serverArgs(path, windows);
    if (!args) {
      commandState = "idle";
      guide.textContent = "Keebye couldn’t read a usable app path. Reopen the app from its install folder or try again.";
      retry.hidden = false;
      return;
    }
    commandState = "ready";
    guide.textContent = "Run your agent’s command once in " + (windows ? "PowerShell" : "Terminal (zsh)") + ", then turn on Ask by voice in Agent tools.";
    document.getElementById("mcp-command-claude")!.textContent = "claude mcp add --transport stdio --scope user keebye " + args;
    document.getElementById("mcp-command-codex")!.textContent = "codex mcp add keebye " + args;
    const buttons = document.querySelectorAll<HTMLButtonElement>("#int-developer [data-copy]");
    for (const button of buttons) button.disabled = false;
    if (document.activeElement === retry) buttons[0].focus();
    retry.hidden = true;
  }

  function showCategory(cat: string): void {
    for (const button of document.querySelectorAll<HTMLButtonElement>(".int-cat")) {
      const current = button.dataset.cat === cat;
      button.setAttribute("aria-current", String(current));
      document.getElementById(button.getAttribute("aria-controls")!)!.hidden = !current;
    }
    if (cat === "developer") void loadCommands();
  }

  function wire(): void {
    document.querySelector("#int-terminal .int-icon")?.replaceChildren(terminalIcon());
    for (const button of document.querySelectorAll<HTMLButtonElement>(".int-cat")) {
      button.addEventListener("click", () => showCategory(button.dataset.cat!));
    }
    for (const button of document.querySelectorAll<HTMLButtonElement>(".int-unlock, #factory-unlock")) {
      button.addEventListener("click", () => checkDue ? openCheck() : openPricing());
    }
    document.getElementById("mcp-retry")?.addEventListener("click", () => void loadCommands());
    let copyRequest = 0;
    const feedback = document.getElementById("mcp-copy-status")!;
    for (const button of document.querySelectorAll<HTMLButtonElement>("#int-developer [data-copy]")) {
      button.addEventListener("click", async () => {
        if (commandState !== "ready") return;
        const code = document.getElementById(button.dataset.copy!)!;
        const request = ++copyRequest;
        const focus = document.activeElement;
        feedback.textContent = "";
        const copied = await copyText(code.textContent!);
        if (request !== copyRequest || !button.isConnected || button.closest("[hidden]")) return;
        const name = button.closest(".command")!.querySelector(".command-label")!.textContent;
        // A permission prompt can finish after the user has moved on.
        if (!copied && focus !== document.activeElement) return;
        if (!copied) window.getSelection()?.selectAllChildren(code);
        confirmCopied(button, copied);
        feedback.textContent = copied ? `Copied ${name} setup command.` : `${name} command selected. Press ${copyShortcut()} to copy.`;
      });
    }
    for (const toggle of document.querySelectorAll<HTMLInputElement>(".int-row input.switch")) {
      toggle.addEventListener("change", render);
    }
    void refreshTargets();
  }

  return { wire, render, setCapabilities, setAgents, showCategory };
}
