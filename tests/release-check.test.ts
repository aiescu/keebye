import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { fileProblems, placesOfVersion, signatureProblem, versionOfExe, versionProblems } from "../scripts/check-release.mjs";

const sha = (text: string) => createHash("sha256").update(text).digest("hex");
/** What GitHub lists for the last release, shortened. */
const published = [
  { tag: "v0.2.0", files: { "Keebye_0.2.0_aarch64.dmg": sha("old dmg"), "Keebye.app.tar.gz": sha("old app") } },
  { tag: "v0.1.0", files: {} },
];

test("every file that names the app's version names the same one", () => {
  const places = placesOfVersion();
  expect(Object.values(places)).toHaveLength(6);
  for (const version of Object.values(places)) expect(version).toMatch(/^\d+\.\d+\.\d+$/);
  expect(new Set(Object.values(places)).size).toBe(1);
});

describe("the version", () => {
  const everywhere = (version: string) => ({ "package.json": version, "Cargo.lock": version });

  test("may not be the published one again", () => {
    expect(versionProblems(everywhere("0.2.0"), published)).toEqual([
      "0.2.0 is not higher than v0.2.0, which is already published.",
    ]);
  });

  test("is compared by number and against every published tag", () => {
    expect(versionProblems(everywhere("0.3.0"), published)).toEqual([]);
    expect(versionProblems(everywhere("0.10.0"), [{ tag: "v0.9.0", files: {} }])).toEqual([]);
    expect(versionProblems(everywhere("0.2.1"), [...published, { tag: "v0.10.0", files: {} }])).toHaveLength(1);
  });

  test("is the same in every place", () => {
    expect(versionProblems({ "package.json": "0.3.0", "Cargo.lock": "0.1.0" }, published)).toEqual([
      "The version differs: package.json has 0.3.0, Cargo.lock has 0.1.0.",
    ]);
    expect(versionProblems({ "package.json": "0.3.0", "Cargo.lock": undefined }, published)).toHaveLength(1);
  });

  test("cannot be judged without a published release", () => {
    expect(versionProblems(everywhere("0.3.0"), [])).toHaveLength(1);
  });
});

describe("the files", () => {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyId = Buffer.from("12345678");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  const text = (lines: string[]) => Buffer.from(lines.join("\n") + "\n").toString("base64");
  const pubkey = text(["untrusted comment: public key", Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64")]);
  /** Signs like `tauri signer`: the BLAKE2b hash of the file, then that signature with its comment. */
  function signed(content: string, comment = "timestamp:1\tfile:Keebye.app.tar.gz"): string {
    const signature = sign(null, createHash("blake2b512").update(content).digest(), privateKey);
    const all = sign(null, Buffer.concat([signature, Buffer.from(comment)]), privateKey);
    return text(["untrusted comment: signature", Buffer.concat([Buffer.from("ED"), keyId, signature]).toString("base64"),
      `trusted comment: ${comment}`, all.toString("base64")]);
  }

  const app = "new app";
  const feed = (change: object = {}, platform: object = {}) => JSON.stringify({
    version: "0.3.0", notes: "Needs macOS 13.4 or later.", platforms: { "darwin-aarch64": {
      signature: signed(app),
      url: "https://github.com/aiescu/keebye-releases/releases/download/v0.3.0/Keebye.app.tar.gz", ...platform,
    } }, ...change,
  });
  const file = (name: string, content: string, version?: string) => ({ name, content: Buffer.from(content), sha256: sha(content), version });
  const mac = () => [
    file("Keebye_0.3.0_aarch64.dmg", "new dmg", "0.3.0"),
    file("Keebye.app.tar.gz", app, "0.3.0"),
    file("Keebye.app.tar.gz.sig", signed(app)),
    file("latest.json", feed()),
  ];
  const candidate = { version: "0.3.0", minimumMac: "13.4", pubkey };
  const problems = (files: ReturnType<typeof mac>) => fileProblems(candidate, files, published);
  const swap = (name: string, ...by: ReturnType<typeof mac>) => mac().flatMap(entry => entry.name === name ? by : [entry]);

  test("of one build pass, with or without the Windows installers", () => {
    expect(problems(mac())).toEqual([]);
    expect(problems([...mac(), file("Keebye_0.3.0_x64-setup.exe", "exe", "0.3.0"), file("Keebye_0.3.0_x64_en-US.msi", "msi")])).toEqual([]);
  });

  test("of another version do not", () => {
    expect(problems([...mac(), file("Keebye_0.2.0_x64-setup.exe", "exe", "0.2.0")])).toEqual([
      "Keebye_0.2.0_x64-setup.exe is not a file of version 0.3.0.",
    ]);
    expect(problems(swap("Keebye.app.tar.gz", file("Keebye.app.tar.gz", app, "0.2.0")))).toEqual([
      "Keebye.app.tar.gz contains version 0.2.0, not 0.3.0.",
    ]);
  });

  test("with a new name and old content do not", () => {
    expect(problems(swap("Keebye_0.3.0_aarch64.dmg", file("Keebye_0.3.0_aarch64.dmg", "old dmg", "0.2.0")))).toEqual([
      "Keebye_0.3.0_aarch64.dmg contains version 0.2.0, not 0.3.0.",
      "Keebye_0.3.0_aarch64.dmg is Keebye_0.2.0_aarch64.dmg from v0.2.0 under a new name.",
    ]);
  });

  test("whose version cannot be read do not", () => {
    expect(problems(swap("Keebye_0.3.0_aarch64.dmg", file("Keebye_0.3.0_aarch64.dmg", "new dmg")))).toEqual([
      "Could not read the version inside Keebye_0.3.0_aarch64.dmg.",
    ]);
  });

  test("have to be complete, because installed apps ask the newest release for its feed", () => {
    expect(problems(swap("latest.json"))).toEqual(["latest.json is missing."]);
    expect(problems([])).toHaveLength(4);
  });

  test("need a signature that belongs to this build", () => {
    const old = signed("app from yesterday");
    expect(problems([mac()[0], mac()[1], file("Keebye.app.tar.gz.sig", old), file("latest.json", feed({}, { signature: old }))])).toEqual([
      "Keebye.app.tar.gz.sig does not belong to Keebye.app.tar.gz. Installed apps would refuse the update.",
    ]);
  });

  test("need a feed that names this version, this file, its signature and the oldest macOS", () => {
    const wrong = (text: string) => problems(swap("latest.json", file("latest.json", text)));
    expect(wrong(feed({ version: "0.2.0" }))).toEqual(["latest.json announces 0.2.0, not 0.3.0."]);
    expect(wrong(feed({}, { url: "https://github.com/aiescu/keebye-releases/releases/download/v0.2.0/Keebye.app.tar.gz" }))).toEqual([
      "latest.json sends darwin-aarch64 to https://github.com/aiescu/keebye-releases/releases/download/v0.2.0/Keebye.app.tar.gz, which is not a file of this release.",
    ]);
    expect(wrong(feed({}, { signature: "other" }))).toEqual(["latest.json carries another signature for darwin-aarch64 than the file beside it."]);
    expect(wrong(feed({ platforms: {} }))).toEqual(["latest.json has no update for darwin-aarch64."]);
    expect(wrong(feed({ notes: "Faster." }))).toEqual(['latest.json does not say "macOS 13.4" in its notes. They are what a user reads before installing.']);
    expect(wrong("not json")).toEqual(["latest.json cannot be read."]);
  });
});

test("a signature is read the way the published 0.2.0 was signed", () => {
  const { plugins } = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
  const published = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUV0pPMUNJc1I0cDRDNEQrKy9rUUMwTHgrYXF6bUVJckgzQUhFdUtDZG5ESjYwcWJhTWo2QnhrNHJ6aUY1Ry8yYjZCeDRNMWI3T3RZOUtrQnhweDVrVnZQbUYrVHZ5VHc4PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzg0NTQ3Nzg5CWZpbGU6S2VlYnllLmFwcC50YXIuZ3oKclppNTY1U3BNeGhOSDEwN0w5eFpSWHFPTXZkV2dxU0V1bVpjQ0NIM21RTkVDVFN5Q3JXSkpTY1k4K01ZbFdXSUNGWmVaMllyck1ZRVMxR2pRYXhLQ2c9PQo=";
  const { pubkey } = plugins.updater;
  // The signed comment is intact, but this is not the file it was made for.
  expect(signatureProblem(pubkey, published, Buffer.from("another file"))).toBe("file");
  const later = Buffer.from(published, "base64").toString().replace("timestamp:1784547789", "timestamp:1784547780");
  expect(signatureProblem(pubkey, Buffer.from(later).toString("base64"), Buffer.from("another file"))).toBe("comment");
});

test("the version of a Windows installer is read from its version resource", () => {
  const wide = (text: string) => Buffer.from(text, "utf16le");
  const exe = Buffer.concat([Buffer.from("MZ"), wide("ProductVersion\0read this key"), wide("\u0001ProductVersion\0\u00000.3.0\0D"), Buffer.from("end")]);
  expect(versionOfExe(exe)).toBe("0.3.0");
  expect(versionOfExe(Buffer.from("MZ"))).toBeUndefined();
});

test("the Windows job starts only by hand, for one named commit, and can only read", () => {
  const job = readFileSync(".github/workflows/windows-client.yml", "utf8");
  const triggers = job.match(/^on:\n((?:[ #].*\n)+)/m)![1];
  expect(triggers.match(/^ {2}\w+/gm)).toEqual(["  workflow_dispatch"]);
  expect(triggers).toMatch(/commit:\n(?: {8}.*\n)* {8}required: true/);
  expect(job).toContain("ref: ${{ inputs.commit }}");
  expect(job.match(/^ *permissions:\n(?: +.*\n)+/gm)).toEqual(["permissions:\n  contents: read\n"]);
  expect(job).not.toMatch(/secrets\.|gh release|action-gh-release|upload-release/);
});
