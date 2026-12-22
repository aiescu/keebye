import { invoke } from "@tauri-apps/api/core";

/**
 * Why saved history cannot be opened, in the app's own words for the user, or
 * null while it works. The answer holds until Keebye starts again.
 */
export async function historyProblem(): Promise<string | null> {
  try {
    const stats = await invoke<{ problem?: string | null } | null>("history_stats");
    return stats?.problem || null;
  } catch {
    return null;
  }
}
