import type { Settings } from "./settings-types";
import { factoryKeys, isWindows } from "./custom-hotkey";

export type Destination = NonNullable<Settings["factory_destination"]>;
export const destinations: Record<Destination, string> = {
  chatgpt: "ChatGPT", claude: "Claude", tasks: "Coding task",
};
export const isDestination = (value?: string): value is Destination =>
  Boolean(value && Object.prototype.hasOwnProperty.call(destinations, value));

type Pair = Pick<Settings, "hotkey" | "factory_modifier">;
export const quickPair: Pair = isWindows()
  ? { hotkey: "Fn", factory_modifier: "RightShift" }
  : { hotkey: "RightCmd", factory_modifier: "RightOption" };

// Spell out the order in instructions and accessible names. The first
// key must already be held when the dictation key goes down.
type Shortcut = Parameters<typeof factoryKeys>[0] & Partial<Pick<Settings, "dictation_mode">>;
/** A key as a screen reader should say it. "⌥ Option" says its name already. */
export const spokenKey = (key: string) => key.replace(/^[⌥⇧⌃] (?!\+)/, "")
  .replace("⌘", "Command").replace("⌥", "Option").replace("⇧", "Shift").replace("⌃", "Control");
export function shortcutOrder(settings: Shortcut): string {
  return factoryKeys(settings).filter(Boolean).map(spokenKey).join(settings.dictation_mode === "tap" ? ", then tap " : ", then ");
}

export function tapStopHint(settings: Shortcut): string {
  // The destination is latched at key-down. Only the dictation key needs
  // to be tapped a second time to stop a tap-mode recording.
  return settings.dictation_mode === "tap" ? ` Tap ${spokenKey(factoryKeys(settings)[1])} again to finish.` : "";
}

export function draftGesture(settings: Shortcut): string {
  return `Hold ${shortcutOrder(settings)} and speak.` + tapStopHint(settings);
}

// The Windows hook reserves a held Right Alt and Ctrl followed by Right Alt
// for AltGr. A plain Right Alt press can still trigger dictation.
export function reservedForAltGr({ hotkey, factory_modifier }: Pair): boolean {
  return isWindows() && (factory_modifier === "RightOption"
    || (hotkey === "RightOption" && factory_modifier === "Control"));
}

export const altGrHint = "Keebye reserves this shortcut for AltGr. Choose Right Shift + Right Ctrl instead.";
/** No second key helps then: the listener knows a custom shortcut only as dictation. */
export const customHint = (to: string) => `A custom shortcut always dictates. Pick a single key to ${to} with it.`;

export function conflictingKeys(pair: Pair): boolean {
  const { hotkey, factory_modifier: modifier } = pair;
  if (isWindows()) {
    // Option means Left Alt on Windows, so it can precede a Right Alt trigger.
    return reservedForAltGr(pair) || (hotkey === "LeftOption" && modifier === "Option")
      || (hotkey === "Fn" && modifier === "Control");
  }
  return (hotkey === "RightOption" && modifier === "RightOption")
    || (hotkey.endsWith("Option") && modifier === "Option");
}

export function desktopNote(destination: Destination): string {
  if (destination === "tasks") return "Review the project, permissions and agent before you start.";
  const app = destinations[destination];
  return isWindows()
    ? `Keep the Microsoft Store version of ${app} open with its message box selected.`
    : `Keebye brings the ${app} desktop app forward. Select the message box to receive a draft.`;
}
