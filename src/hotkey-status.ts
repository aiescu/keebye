import type { Settings } from "./settings-types";

/** Snapshot from hotkey_status and the hotkey-armed event. */
export interface HotkeyStatus { requested: string; armed: string | null }
type Selection = Pick<Settings, "hotkey" | "custom_hotkey">;

/** Mirrors HotKey::id and Chord::id. Display names vary by platform. */
export function hotkeyId(settings: Selection): string | null {
  if (settings.hotkey !== "Custom") return settings.hotkey;
  const key = settings.custom_hotkey;
  if (!key?.code) return null;
  const parts = [key.ctrl && "Ctrl", key.alt && "Alt", key.shift && "Shift", key.meta && "Meta", key.code];
  return "Custom:" + parts.filter(Boolean).join("+");
}

/** A refused replacement can leave the previous listener active. */
export function hotkeyActive(settings: Selection, status: HotkeyStatus | undefined | null): boolean {
  return !!status?.requested && status.requested === status.armed && status.requested === hotkeyId(settings);
}
