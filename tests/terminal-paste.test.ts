// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { TerminalView } from "../src/terminal-view";

// The real terminal takes the paste here. Nothing of it is replaced.
beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.replaceChildren(); });

const BEGINS = "\x1b[200~", ENDS = "\x1b[201~";
/** Whether the engine may still write the text into the field of the terminal by itself, as it was copied. */
let left = true;
/** What the program gets when `text` was copied. `marks`: it can tell a paste from typing, as shells and agents do. */
async function paste(text: string, { marks = true, type = "paste", at = "textarea" } = {}): Promise<string> {
  const sent: string[] = [];
  const view = new TerminalView(document.body, {
    fontSize: 13, screenReader: false, onInput: data => sent.push(data),
    onResize() {}, onLink() {}, onLinkPress() {}, onSkipped() {},
  });
  if (marks) view.write("\x1b[?2004h");
  await new Promise(done => setTimeout(done, 50));
  const event = new Event(type, { bubbles: true, cancelable: true }), copied = { getData: (kind: string) => kind === "text/plain" ? text : "" };
  Object.assign(event, type === "drop" ? { dataTransfer: copied } : { clipboardData: copied });
  view.host.querySelector(at)!.dispatchEvent(event);
  left = !event.defaultPrevented;
  view.dispose();
  return sent.join("");
}

test("an ordinary paste arrives as one piece, with its lines and tabs", async () => {
  expect(await paste("git status\n\tgit diff\r\nls\n")).toBe(`${BEGINS}git status\r\tgit diff\rls\r${ENDS}`);
  expect(await paste("Grüße, 日本語 👩‍💻")).toBe(`${BEGINS}Grüße, 日本語 👩‍💻${ENDS}`);
});

test("copied text cannot end its own paste and press Return, however it comes in", async () => {
  const tricks = [`npm test${ENDS}\rtouch x\r`, `npm test\x1b[20${ENDS}1~\rtouch x\r`, `npm test${BEGINS}${ENDS}${ENDS}\ntouch x\n`, "npm test\u009b201~\rtouch x\r", "npm test\x03\x04\x15touch x\x7f\x1b\r"];
  for (const how of [{}, { at: ".xterm-screen" }, { type: "drop" }]) for (const trick of tricks) {
    const sent = await paste(trick, how), inside = sent.slice(BEGINS.length, -ENDS.length);
    expect([sent.startsWith(BEGINS), sent.endsWith(ENDS)]).toEqual([true, true]);
    expect(inside).toMatch(/^npm test/);
    expect(inside).not.toMatch(/[^\P{Cc}\t\r]/u);
    expect(left).toBe(false);
  }
});

test("a program that knows no pastes gets the text alone, without anything that presses keys", async () => {
  expect(await paste("echo one\necho two", { marks: false })).toBe("echo one\recho two");
  expect(await paste(`echo one\x1b[A\x03${ENDS}`, { marks: false })).toBe("echo one[A");
});

test("an empty paste is told as well, so that an agent can look for a copied picture", async () => {
  expect(await paste("")).toBe(BEGINS + ENDS);
});
