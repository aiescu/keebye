import { readdirSync, readFileSync } from "node:fs";
import { expect, it } from "vitest";

// A sentence ends with a period. A dash alone still stands for "no value yet".
it("no text on a page uses a dash as a pause", () => {
  const pages = [...readdirSync(".").filter(file => file.endsWith(".html")), ...readdirSync("src").filter(file => file.endsWith(".ts")).map(file => "src/" + file)];
  const paused = pages.flatMap(file => readFileSync(file, "utf8").replace(/<!--[\s\S]*?-->|\/\*[\s\S]*?\*\/|(^|\s)\/\/.*$/gm, "$1").split("\n")
    .filter(line => / [—–] /.test(line)).map(line => `${file}: ${line.trim()}`));
  expect(paused).toEqual([]);
});
