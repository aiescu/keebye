import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

// The bundled speech runtime is built for macOS 13.4 and uses system functions
// that older versions lack, so a lower number lets the app install and then fail.
test("the app, the local build and the README name the macOS version the speech runtime needs", () => {
  const { bundle } = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
  expect(bundle.macOS.minimumSystemVersion).toBe("13.4");
  expect(readFileSync("scripts/build-macos-local.sh", "utf8")).toContain("${MACOSX_DEPLOYMENT_TARGET:-13.4}");
  expect(readFileSync("README.md", "utf8")).toContain("Apple Silicon, macOS 13.4 or later");
});

test("the README names the systems Keebye does not open on before it says how to start", () => {
  const install = readFileSync("README.md", "utf8").split("\n## ").find(part => part.startsWith("Install\n"))!;
  const warning = install.indexOf("does not open on a Mac with an Intel processor, on macOS 13.3 or older, or on 32-bit Windows");
  expect(warning).toBeGreaterThan(0);
  expect(warning).toBeLessThan(install.indexOf("Open Keebye, sign in"));
});
