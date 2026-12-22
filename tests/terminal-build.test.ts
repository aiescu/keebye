// @vitest-environment node
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
// @ts-expect-error jsdom has no types here
import { JSDOM, VirtualConsole } from "jsdom";
import { resolveConfig, transformWithEsbuild } from "vite";
import { expect, test } from "vitest";

// The other tests run the code as it is written. The window runs what the build made of it.
test("the terminal still answers Codex's first questions after the page is made small", async () => {
  const { build } = await resolveConfig({ logLevel: "silent" }, "build");
  const file = createRequire(import.meta.url).resolve("@xterm/xterm/lib/xterm.mjs");
  const { code } = await transformWithEsbuild(readFileSync(file, "utf8"), file, { minify: true, target: build.target || undefined, format: "iife", globalName: "xterm", sourcemap: false });
  const { window } = new JSDOM("", { runScripts: "outside-only", virtualConsole: new VirtualConsole() });
  window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  window.eval(code + ";window.Terminal=xterm.Terminal");
  const term = new window.Terminal({ allowProposedApi: true }), answers: string[] = [];
  term.onData((data: string) => answers.push(data));
  term.write("\x1b[8$p\x1b[?1007$p\x1b[cOpenAI Codex");
  await expect.poll(() => term.buffer.active.getLine(0).translateToString(true)).toBe("OpenAI Codex");
  expect(answers).toEqual(["\x1b[8;0$y", "\x1b[?1007;0$y", "\x1b[?1;2c"]);
  window.close();
});
