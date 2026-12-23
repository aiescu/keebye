import { getName } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import type { PermissionsStatus } from "./settings-types";

// Several independently signed copies can appear side by side in System
// Settings. Only the name is constant. Always probe the actual grants again.
let bundleName: Promise<string> | undefined;
function permissionAppName() {
  return bundleName ??= getName().then(name => name.trim() || "Keebye").catch(() => "Keebye");
}

/** macOS listener access alone does not establish permission to post keys. */
export async function insertionScope() {
  const scope = await invoke<unknown>("insertion_access");
  if (scope === "granted" || scope === "selected" || scope === "blocked") return scope;
  throw new Error("Couldn’t check text insertion access.");
}

export async function checkPermissions(windows: boolean) {
  const [status, scope, appName] = await Promise.all([
    invoke<PermissionsStatus>("permissions_status"),
    windows ? undefined : insertionScope(),
    windows ? "Keebye" : permissionAppName(),
  ]);
  return { ...status, scope: status.accessibility ? scope : undefined, appName };
}
