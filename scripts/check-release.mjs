// Run on a Mac before publishing, with a folder that holds exactly the files of the release:
//   node scripts/check-release.mjs path/to/folder
// Without a folder it only checks the version. It reads the published releases and changes nothing.
import { execFileSync } from "node:child_process";
import { createHash, createPublicKey, verify } from "node:crypto";
import { mkdtempSync, readdirSync, readFileSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const RELEASES = "aiescu/keebye-releases";
const UPDATE = "Keebye.app.tar.gz";

/** Every file that names the app's version. The Rust package is also what `keebye mcp` reports. */
export function placesOfVersion(read = path => readFileSync(join(root, path), "utf8")) {
  const lock = JSON.parse(read("package-lock.json"));
  return {
    "src-tauri/tauri.conf.json": JSON.parse(read("src-tauri/tauri.conf.json")).version,
    "package.json": JSON.parse(read("package.json")).version,
    "package-lock.json": lock.version,
    "package-lock.json, first package": lock.packages[""].version,
    "src-tauri/Cargo.toml": read("src-tauri/Cargo.toml").match(/^\[package\][^[]*?^version = "(.+)"/m)?.[1],
    "Cargo.lock": read("Cargo.lock").match(/^name = "keebye"\r?\nversion = "(.+)"/m)?.[1],
  };
}

const numbers = version => version.replace(/^v/, "").split(".").map(Number);
function higher(a, b) {
  const [left, right] = [numbers(a), numbers(b)];
  const at = [0, 1, 2].find(i => left[i] !== right[i]);
  return at !== undefined && left[at] > right[at];
}

/** `published` holds `{ tag, files: { name: sha256 } }` for each published release. */
export function versionProblems(places, published) {
  const [version, ...others] = Object.values(places);
  if (!version || others.some(other => other !== version)) {
    return [`The version differs: ${Object.entries(places).map(([place, value]) => `${place} has ${value ?? "none"}`).join(", ")}.`];
  }
  const newest = published.map(release => release.tag).reduce((a, b) => (higher(b, a) ? b : a), "v0.0.0");
  if (newest === "v0.0.0") return ["No published release was found to compare with."];
  return higher(version, newest) ? [] : [`${version} is not higher than ${newest}, which is already published.`];
}

/** What is wrong with an update signature: "comment", "file" or nothing. Installed apps check the same two. */
export function signatureProblem(pubkey, signature, content) {
  const lines = text => Buffer.from(text, "base64").toString().split("\n");
  const key = createPublicKey({
    key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), Buffer.from(lines(pubkey)[1], "base64").subarray(10)]),
    format: "der", type: "spki",
  });
  const [, own = "", trusted = "", all = ""] = lines(signature);
  const bytes = Buffer.from(own, "base64").subarray(10);
  const comment = Buffer.from(trusted.replace("trusted comment: ", ""));
  if (!verify(null, Buffer.concat([bytes, comment]), key, Buffer.from(all, "base64"))) return "comment";
  return verify(null, createHash("blake2b512").update(content).digest(), key, bytes) ? undefined : "file";
}

/** The version Windows shows in the properties of an .exe. */
export function versionOfExe(content) {
  const key = Buffer.from("ProductVersion\0", "utf16le");
  for (let at = content.indexOf(key); at >= 0; at = content.indexOf(key, at + 1)) {
    const value = content.subarray(at + key.length, at + key.length + 80).toString("utf16le").match(/^\0*(\d[\d.]*)\0/);
    if (value) return value[1];
  }
  return undefined;
}

function feedProblems({ version, minimumMac }, feedFile, files) {
  let feed;
  try { feed = JSON.parse(feedFile.content.toString()); } catch { return ["latest.json cannot be read."]; }
  const problems = [];
  if (feed.version !== version) problems.push(`latest.json announces ${feed.version}, not ${version}.`);
  if (!feed.platforms?.["darwin-aarch64"]) problems.push("latest.json has no update for darwin-aarch64.");
  for (const [platform, { url, signature }] of Object.entries(feed.platforms ?? {})) {
    const file = files.find(({ name }) => url === `https://github.com/${RELEASES}/releases/download/v${version}/${name}`);
    const beside = files.find(({ name }) => name === `${file?.name}.sig`)?.content.toString().trim();
    if (!file) problems.push(`latest.json sends ${platform} to ${url}, which is not a file of this release.`);
    else if (signature !== beside) problems.push(`latest.json carries another signature for ${platform} than the file beside it.`);
  }
  if (!feed.notes?.includes(`macOS ${minimumMac}`)) {
    problems.push(`latest.json does not say "macOS ${minimumMac}" in its notes. They are what a user reads before installing.`);
  }
  return problems;
}

/** `files` holds `{ name, content, sha256, version }`, where `version` is the one found inside. */
export function fileProblems(candidate, files, published) {
  const { version, pubkey } = candidate;
  const needed = [`Keebye_${version}_aarch64.dmg`, UPDATE, `${UPDATE}.sig`, "latest.json"];
  const windows = [`Keebye_${version}_x64-setup.exe`, `Keebye_${version}_x64_en-US.msi`];
  const problems = [];
  for (const { name, sha256, version: inside } of files) {
    if (![...needed, ...windows].includes(name)) {
      problems.push(`${name} is not a file of version ${version}.`);
      continue;
    }
    if (inside && inside !== version) problems.push(`${name} contains version ${inside}, not ${version}.`);
    if (!inside && /\.(dmg|gz|exe)$/.test(name)) problems.push(`Could not read the version inside ${name}.`);
    for (const release of published) {
      const old = Object.entries(release.files).find(([, digest]) => digest === sha256)?.[0];
      if (old) problems.push(`${name} is ${old} from ${release.tag} under a new name.`);
    }
  }
  const find = name => files.find(file => file.name === name);
  for (const name of needed) if (!find(name)) problems.push(`${name} is missing.`);
  const [update, signature, feed] = needed.slice(1).map(find);
  if (update && signature && signatureProblem(pubkey, signature.content.toString(), update.content)) {
    problems.push(`${UPDATE}.sig does not belong to ${UPDATE}. Installed apps would refuse the update.`);
  }
  return feed ? [...problems, ...feedProblems(candidate, feed, files)] : problems;
}

const versionOfPlist = plist => plist.match(/<key>CFBundleShortVersionString<\/key>\s*<string>(.*?)<\/string>/)?.[1];
const APP_PLIST = "Keebye.app/Contents/Info.plist";

function versionInside(path, content) {
  if (path.endsWith(".exe")) return versionOfExe(content);
  if (path.endsWith(".tar.gz")) return versionOfPlist(execFileSync("tar", ["-xOzf", path, APP_PLIST], { encoding: "utf8" }));
  if (!path.endsWith(".dmg")) return undefined;
  const volume = mkdtempSync(join(tmpdir(), "keebye-release-"));
  execFileSync("hdiutil", ["attach", path, "-readonly", "-nobrowse", "-mountpoint", volume], { stdio: "ignore" });
  try { return versionOfPlist(readFileSync(join(volume, APP_PLIST), "utf8")); } finally {
    execFileSync("hdiutil", ["detach", volume], { stdio: "ignore" });
    rmdirSync(volume);
  }
}

async function main(folder) {
  const answer = await fetch(`https://api.github.com/repos/${RELEASES}/releases?per_page=100`);
  if (!answer.ok) throw new Error(`Could not read the published releases (${answer.status}).`);
  const published = (await answer.json()).map(({ tag_name: tag, assets }) => ({
    tag, files: Object.fromEntries(assets.map(({ name, digest }) => [name, digest?.replace("sha256:", "")])),
  }));
  const places = placesOfVersion();
  const problems = versionProblems(places, published);
  const { version, bundle, plugins } = JSON.parse(readFileSync(join(root, "src-tauri/tauri.conf.json"), "utf8"));
  console.log(`Keebye ${version}, published until now: ${published.map(({ tag }) => tag).join(", ")}`);
  console.log(`Commit ${execFileSync("git", ["-C", root, "rev-parse", "HEAD"], { encoding: "utf8" }).trim()}`);
  if (folder) {
    const files = readdirSync(folder).filter(name => name !== ".DS_Store").map(name => {
      const path = join(folder, name), content = readFileSync(path);
      return { name, content, sha256: createHash("sha256").update(content).digest("hex"), version: versionInside(path, content) };
    });
    for (const { name, content, sha256, version: inside } of files) console.log(`${sha256}  ${content.length}  ${name}${inside ? `, version ${inside} inside` : ""}`);
    const candidate = { version, minimumMac: bundle.macOS.minimumSystemVersion, pubkey: plugins.updater.pubkey };
    problems.push(...fileProblems(candidate, files, published));
    if (files.some(({ name }) => name.endsWith(".msi"))) console.log("The version inside the .msi is not read here. Compare its hash with the one that scripts/build-windows.ps1 printed.");
  }
  if (!problems.length) return console.log(folder ? "The files belong to this release." : "The version is free to use.");
  for (const problem of problems) console.error(`Problem: ${problem}`);
  process.exitCode = 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main(process.argv[2]);
