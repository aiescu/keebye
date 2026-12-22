// @vitest-environment jsdom
import { readFileSync, readdirSync } from "node:fs";
import { afterEach, expect, test, vi } from "vitest";
import { appLabel, targetIcon, terminalIcon } from "../src/app-icons";
import { appName } from "../src/app-name";

afterEach(() => { vi.restoreAllMocks(); });

test("every supported app and command-line target resolves to local PNG artwork", () => {
  for (const name of ["Terminal", "iTerm2", "Warp", "WezTerm", "kitty", "Ghostty", "Alacritty",
    "Windows Terminal", "Command Prompt", "PowerShell", "Windows PowerShell", "Claude Code",
    "Codex", "Gemini CLI", "opencode", "Aider", "Amp", "Droid", "ChatGPT", "Claude"]) {
    const node = targetIcon(name, "agent");
    const src = node.getAttribute("src");
    expect(src, name).toMatch(/^\/icons\/apps\/[a-z-]+\.png$/);
    expect(readFileSync("public" + src).subarray(1, 4).toString()).toBe("PNG");
    expect(node.getAttribute("alt")).toBe("");
  }
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
  expect(terminalIcon().src).toMatch(/windows-terminal\.png$/);
});

test("history recognizes Mac bundles and case-insensitive Windows process names", () => {
  for (const [bundle, file] of [
    ["com.apple.mail", "mail"], ["com.apple.Notes", "notes"], ["com.apple.TextEdit", "textedit"],
    ["com.todesktop.230313mzl4w4u92", "cursor"], ["com.github.wez.wezterm", "wezterm"],
    ["net.kovidgoyal.kitty", "kitty"], ["org.alacritty", "alacritty"],
    ["com.anthropic.claudefordesktop", "claude"], ["com.openai.codex", "chatgpt"],
    ["CHatGPT.EXE", "chatgpt"], ["claude.exe", "claude"], ["chrome.exe", "chrome"],
    ["C:\\Windows\\System32\\cmd.exe", "windows-terminal"], ["WindowsTerminal.exe", "windows-terminal"],
    ["powershell.exe", "powershell"], ["pwsh.exe", "powershell"], ["Code.exe", "vscode"],
  ]) {
    const path = appLabel(appName(bundle)).querySelector("img")?.getAttribute("src");
    expect(path, bundle).toBe("/icons/apps/" + file + ".png");
    expect(readFileSync("public" + path).subarray(1, 4).toString()).toBe("PNG");
  }
});

test("the app's own history identifies the running Keebye edition", () => {
  for (const [bundle, title] of [
    ["com.keebye.app.localtest", "Keebye Local"], ["com.keebye.app", "Keebye"],
    ["com.keebye.app.preview", "Keebye Preview"], ["com.keebye.app.dev", "Keebye Dev"],
  ]) {
    const label = appLabel(appName(bundle));
    expect(label.textContent).toBe(title);
    expect(label.querySelector("img")?.src).toMatch(/128x128.*\.png$/);
  }
});

test("app names remain text and unknown names cannot select an external icon", () => {
  for (const name of ["<img src=x>", "__proto__", "constructor", "https://example.test/secret.png"]) {
    const node = appLabel(name);
    expect(node.textContent).toBe(name);
    expect(node.children.length).toBe(0);
    expect(targetIcon(name, "terminal").classList.contains("g-terminal")).toBe(true);
  }
  expect(appLabel("ChatGPT").querySelector("img")?.src).toMatch(/chatgpt\.png$/);
  expect(appLabel("Claude").querySelector("img")?.src).toMatch(/claude\.png$/);
});

test("only the speech illustrations use vector paths in the desktop screens", () => {
  for (const page of ["settings", "history", "onboarding", "login", "pill", "terminals"]) {
    const dom = new DOMParser().parseFromString(readFileSync(page + ".html", "utf8"), "text/html");
    for (const svg of dom.querySelectorAll("svg")) {
      expect(svg.matches("#ob-sky, .example, .draft-path svg")).toBe(true);
    }
    for (const img of dom.images) {
      expect(img.getAttribute("alt")).toBe("");
      expect(img.getAttribute("src")).toMatch(/^\/icons\/.+\.png$/);
      expect(readFileSync("public" + img.getAttribute("src")).subarray(1, 4).toString()).toBe("PNG");
    }
  }
  for (const file of readdirSync("src").filter(file => /\.(css|ts)$/.test(file))) {
    expect(readFileSync("src/" + file, "utf8"), file).not.toMatch(/<svg\b|data:image\/svg|icons\/[^"']*\.svg/i);
  }
});
