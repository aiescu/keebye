import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));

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
