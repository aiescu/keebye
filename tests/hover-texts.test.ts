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
