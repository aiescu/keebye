// @vitest-environment jsdom
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { env, platform } from "node:process";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createIntegrations } from "../src/integrations";

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ipc);
const clipboard = vi.fn();
const showDeveloper = () => document.querySelector<HTMLButtonElement>('[data-cat="developer"]')!.click();
const code = (id: string) => document.getElementById("mcp-command-" + id)!;
const copy = (id: string) => document.querySelector<HTMLButtonElement>('[data-copy="mcp-command-' + id + '"]')!;
const lookups = () => ipc.invoke.mock.calls.filter(([cmd]) => cmd === "agent_tool_path");
const settle = async () => { for (let i = 0; i < 10; ++i) await Promise.resolve(); };
const devPath = "/Users/Guest/Keebye Dev.app/Contents/MacOS/keebye";
let path: () => unknown;

beforeEach(() => {
  vi.clearAllMocks();
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: clipboard } });
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  document.getElementById("panel-integrations")!.hidden = false;
  path = () => devPath;
  ipc.invoke.mockImplementation(async command => command === "agent_tool_path" ? path() : null);
  createIntegrations(vi.fn()).wire();
});
afterEach(() => { vi.restoreAllMocks(); window.getSelection()?.removeAllRanges(); });

it("waits for the selected app's path, coalesces retries and loads once per dashboard", async () => {
  let finish!: (value: string) => void;
  path = () => new Promise(resolve => { finish = resolve; });
  expect(lookups()).toEqual([]);
  showDeveloper(); showDeveloper();
  expect(lookups()).toEqual([["agent_tool_path"]]);
  for (const id of ["codex", "claude"]) {
    expect(code(id).textContent).toBe("");
    expect(copy(id).disabled).toBe(true);
    copy(id).click();
  }
  expect(clipboard).not.toHaveBeenCalled();
  finish(devPath); await settle();
  showDeveloper();
  expect(lookups()).toHaveLength(1);
  expect(copy("claude").disabled).toBe(false);
  expect(copy("codex").disabled).toBe(false);
  expect(document.getElementById("int-developer")?.textContent).toContain("zsh");
});

it("quotes the exact zsh executable as one argument even with shell punctuation and apostrophes", async () => {
  path = () => "/Volumes/O'Brien/Keebye  $Dev! & $(test) <tag>/target/debug/keebye";
  showDeveloper(); await settle();
  const arg = "'/Volumes/O'\\''Brien/Keebye  $Dev! & $(test) <tag>/target/debug/keebye' mcp";
  expect(code("claude").textContent).toBe("claude mcp add --transport stdio --scope user keebye -- " + arg);
  expect(code("codex").textContent).toBe("codex mcp add keebye -- " + arg);
  expect(code("claude").childElementCount).toBe(0);
  copy("codex").click(); await settle();
  expect(clipboard).toHaveBeenCalledWith(code("codex").textContent);
});

it.each(["C:\\Program Files", "\\\\server\\share", "\\\\?\\C:\\Dev builds"])("handles literal PowerShell arguments under %s", async base => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
  path = () => base + "\\O'Brien’s $Dev & (QA)\\keebye.exe";
  showDeveloper(); await settle();
  const arg = "'--' '" + base + "\\O''Brien’’s $Dev & (QA)\\keebye.exe' mcp";
  expect(code("claude").textContent).toBe("claude mcp add --transport stdio --scope user keebye " + arg);
  expect(code("codex").textContent).toBe("codex mcp add keebye " + arg);
  expect(document.getElementById("int-developer")?.textContent).toContain("PowerShell");
  copy("claude").click(); await settle();
  expect(clipboard).toHaveBeenCalledWith(code("claude").textContent);
});

it.runIf(platform === "win32")("parses a literal path under Windows PowerShell without running any command", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
  const exe = "C:\\O'Brien’s $Dev & (QA)\\Iași\\keebye.exe";
  path = () => exe;
  showDeveloper(); await settle();
  // Only parse the generated text as data. Never register the tool.
  const script = [
    "$ErrorActionPreference = 'Stop'",
    "$tokens = $errors = $null",
    "$tree = [System.Management.Automation.Language.Parser]::ParseInput($env:TEST_COMMAND, [ref]$tokens, [ref]$errors)",
    "$parts = $tree.EndBlock.Statements[0].PipelineElements[0].CommandElements",
    "if ($errors.Count -or $parts.Count -ne 7 -or $parts[4].Value -ne '--' -or $parts[5].Value -cne $env:TEST_EXE -or $parts[6].Value -ne 'mcp') { exit 1 }",
  ].join("\n");
  execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], {
    env: { ...env, TEST_COMMAND: code("codex").textContent!, TEST_EXE: exe }, timeout: 15_000,
  });
});

it.each([null, "", "keebye", "/bad\rpath", "/bad\npath", "/bad\0path", "/bad\u2028path"])("omits untrusted or unusable paths (%j)", async bad => {
  path = () => bad;
  showDeveloper(); await settle();
  expect(code("codex").textContent).toBe("");
  expect(copy("codex").disabled).toBe(true);
  copy("claude").click();
  expect(clipboard).not.toHaveBeenCalled();
  expect(document.getElementById("mcp-retry")?.hidden).toBe(false);
});

it("can recover with the keyboard if the native path is unavailable at first", async () => {
  path = () => { throw "path unavailable"; };
  showDeveloper(); await settle();
  const retry = document.getElementById("mcp-retry") as HTMLButtonElement;
  retry.focus();
  expect(retry.hidden).toBe(false);
  path = () => devPath;
  retry.click(); await settle();
  expect(lookups()).toHaveLength(2);
  expect(retry.hidden).toBe(true);
  expect(document.activeElement).toBe(copy("claude"));
  expect(code("claude").textContent).toContain(devPath);
});

it("announces which command was copied without speaking the install path", async () => {
  showDeveloper(); await settle();
  copy("claude").focus();
  copy("claude").click(); await settle();
  expect(document.activeElement).toBe(copy("claude"));
  const status = document.querySelector('#mcp-copy-status[role="status"]')!;
  expect(status.textContent).toMatch(/Copied Claude Code/);
  expect(status.textContent).not.toContain(devPath);
});

it("selects just the command for manual copying when clipboard access fails", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
  path = () => "C:\\Program Files\\Keebye\\keebye.exe";
  clipboard.mockRejectedValueOnce("denied");
  showDeveloper(); await settle();
  copy("codex").focus();
  copy("codex").click(); await settle();
  expect(window.getSelection()?.toString()).toBe(code("codex").textContent);
  expect(document.getElementById("mcp-copy-status")?.textContent).toMatch(/Codex.*Ctrl\+C/);
  expect(copy("codex").textContent).toBe("Press Ctrl+C");
});

it("leaves a new selection alone if the copy failure was delayed", async () => {
  let fail!: (reason: unknown) => void;
  clipboard.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
  showDeveloper(); await settle();
  copy("claude").focus();
  copy("claude").click();
  copy("codex").focus();
  window.getSelection()!.selectAllChildren(code("codex"));
  fail("unavailable"); await settle();
  expect(window.getSelection()?.toString()).toBe(code("codex").textContent);
  expect(document.activeElement).toBe(copy("codex"));
});
