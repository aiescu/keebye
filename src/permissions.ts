import { invoke } from "@tauri-apps/api/core";
import type { PermissionsStatus } from "./settings-types";

/** macOS listener access alone does not establish permission to post keys. */
export async function insertionScope() {
  const scope = await invoke<unknown>("insertion_access");
  if (scope === "granted" || scope === "selected" || scope === "blocked") return scope;
  throw new Error("Couldn’t check text insertion access.");
}

export async function checkPermissions(windows: boolean) {
  const [status, scope] = await Promise.all([
    invoke<PermissionsStatus>("permissions_status"),
    windows ? undefined : insertionScope(),
  ]);
  return { ...status, scope: status.accessibility ? scope : undefined };
}
