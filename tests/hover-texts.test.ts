import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const pages = ["settings.html", "history.html", "onboarding.html", "login.html"].map(file => [file, readFileSync(file, "utf8")] as const);
const attributes = (tag: string) => Object.fromEntries([...tag.matchAll(/ ([\w-]+)="([^"]*)"/g)].map(([, name, value]) => [name, value]));

test.each(pages)("the hover texts in %s are short and plain", (_file, html) => {
  for (const [tag, rest] of [...html.matchAll(/<[a-z][^<>]*\bdata-hover="[^<>]*>([^<]*)/g)]) {
    const own = attributes(tag);
    for (const text of [own["data-hover"], own["data-hover-windows"]].filter(text => text !== undefined)) {
      expect(text.length, text).toBeLessThanOrEqual(90);
      expect(text, text).toMatch(/^[A-Z]/);
      expect(text, text).not.toMatch(/[—"]|&quot;/);
      // It would only repeat what stands there, or what a screen reader has just said.
      for (const said of [rest, own["aria-label"], own.placeholder]) expect(text.replace(/\.$/, "")).not.toBe(said?.trim());
    }
    // The system would show a second text.
    expect(own.title, tag).toBeUndefined();
  }
});

test("a button or link that opens or changes something says so before the click", () => {
  const html = pages.map(([, text]) => text).join("") + readFileSync("src/custom-hotkey.ts", "utf8");
  for (const id of ["rerun-setup", "custom-hotkey-save", "terms", "privacy"])
    expect(attributes(html.match(new RegExp(`<[^<>]* id="${id}"[^<>]*>`))![0])["data-hover"], id).toBeTruthy();
});
