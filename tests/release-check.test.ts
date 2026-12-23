import { expect, test } from "vitest";
import { placesOfVersion } from "../scripts/check-release.mjs";

test("the installers, both package files, both lock files and the voice tool carry one version", () => {
  const places = placesOfVersion();
  expect(Object.values(places)).toHaveLength(6);
  for (const version of Object.values(places)) expect(version).toMatch(/^\d+\.\d+\.\d+$/);
  expect(new Set(Object.values(places)).size).toBe(1);
});
