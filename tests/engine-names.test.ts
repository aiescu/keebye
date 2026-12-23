// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { ENGINE_NAMES } from "../src/engine-names";

it("the names of the speech engines are the ones in Settings → Speech", () => {
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  const options = [...document.querySelectorAll<HTMLOptionElement>("#stt-engine option")];
  expect(options.map(option => option.value).sort()).toEqual(Object.keys(ENGINE_NAMES).sort());
  for (const option of options) expect(option.textContent).toContain(ENGINE_NAMES[option.value as keyof typeof ENGINE_NAMES]);
});
