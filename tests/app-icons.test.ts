// @vitest-environment jsdom
import { readFileSync, readdirSync } from "node:fs";
import { afterEach, expect, test, vi } from "vitest";
import { appLabel, targetIcon, terminalIcon } from "../src/app-icons";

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
  for (const page of ["settings", "history", "onboarding", "login", "pill"]) {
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
