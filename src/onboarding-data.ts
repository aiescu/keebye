// Static content for onboarding: the languages Keebye's engines speak, the use
// cases, and how each push-to-talk key is drawn as a keycap.

import { formatCustomHotkey, formatHotkey, isWindows } from "./custom-hotkey";
import type { Hotkey, Settings } from "./settings-types";

export interface Language { code: string; name: string; native: string }

/** English and Romanian first, then the rest of the 25 European languages the
 * Parakeet v3 and Canary v2 models transcribe (`CANARY_V2_LANGUAGES`). */
export const LANGUAGES: Language[] = [
  { code: "en", name: "English", native: "English" },
  { code: "ro", name: "Romanian", native: "Română" },
  { code: "bg", name: "Bulgarian", native: "Български" },
  { code: "hr", name: "Croatian", native: "Hrvatski" },
  { code: "cs", name: "Czech", native: "Čeština" },
  { code: "da", name: "Danish", native: "Dansk" },
  { code: "nl", name: "Dutch", native: "Nederlands" },
  { code: "et", name: "Estonian", native: "Eesti" },
  { code: "fi", name: "Finnish", native: "Suomi" },
  { code: "fr", name: "French", native: "Français" },
  { code: "de", name: "German", native: "Deutsch" },
  { code: "el", name: "Greek", native: "Ελληνικά" },
  { code: "hu", name: "Hungarian", native: "Magyar" },
  { code: "it", name: "Italian", native: "Italiano" },
  { code: "lv", name: "Latvian", native: "Latviešu" },
  { code: "lt", name: "Lithuanian", native: "Lietuvių" },
  { code: "mt", name: "Maltese", native: "Malti" },
  { code: "pl", name: "Polish", native: "Polski" },
  { code: "pt", name: "Portuguese", native: "Português" },
  { code: "ru", name: "Russian", native: "Русский" },
  { code: "sk", name: "Slovak", native: "Slovenčina" },
  { code: "sl", name: "Slovenian", native: "Slovenščina" },
  { code: "es", name: "Spanish", native: "Español" },
  { code: "sv", name: "Swedish", native: "Svenska" },
  { code: "uk", name: "Ukrainian", native: "Українська" },
];

const fold = (text: string) => text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();

export function matchesLanguage(language: Language, query: string): boolean {
  const q = fold(query.trim());
  return !q || [language.name, language.native, language.code].some(field => fold(field).includes(q));
}

export interface UseCase { id: string; title: string; body: string; soon?: boolean }

export const USE_CASES: UseCase[] = [
  { id: "write", title: "Messages and notes", body: "Write a quick reply or capture a thought." },
  { id: "terminal", title: "Terminal prompts", body: "Speak a prompt and review it before pressing Enter." },
  { id: "agents", title: "Tasks for an assistant", body: "Use Factory to draft a task for ChatGPT or Claude." },
  { id: "meetings", title: "Meeting notes", body: "Notes and a summary of your calls.", soon: true },
  { id: "transcribe", title: "Transcribe files", body: "Turn recordings into text.", soon: true },
];

export const OTHER_PREFIX = "other:";

export type PresetHotkey = Exclude<Hotkey, "Custom">;
export interface Keycap { glyph: string; label: string }

export const PRESETS: { id: PresetHotkey; keycap: Keycap; chip: string }[] = [
  { id: "RightCmd", keycap: { glyph: "⌘", label: "right command" }, chip: "Right ⌘" },
  { id: "RightOption", keycap: { glyph: "⌥", label: "right option" }, chip: "Right ⌥" },
  { id: "Fn", keycap: { glyph: "fn", label: "globe" }, chip: "Fn / Globe" },
  { id: "LeftOption", keycap: { glyph: "⌥", label: "left option" }, chip: "Left ⌥" },
  { id: "LeftCmd", keycap: { glyph: "⌘", label: "left command" }, chip: "Left ⌘" },
];

/** A lone modifier press in the capture box, by `KeyboardEvent.code`. */
export const MODIFIER_CODES: Record<string, PresetHotkey> = {
  ...(isWindows() ? { ControlRight: "Fn" } : {}),
  MetaLeft: "LeftCmd", MetaRight: "RightCmd", AltLeft: "LeftOption", AltRight: "RightOption",
};

export function keycapsFor(settings: Pick<Settings, "hotkey" | "custom_hotkey">): Keycap[] {
  if (settings.hotkey === "Custom") {
    return settings.custom_hotkey
      ? formatCustomHotkey(settings.custom_hotkey).split(" + ").map(glyph => ({ glyph, label: "" }))
      : [{ glyph: "?", label: "custom" }];
  }
  if (isWindows()) {
    const [label, glyph] = formatHotkey(settings).split(" ");
    return [{ glyph, label }];
  }
  const preset = PRESETS.find(item => item.id === settings.hotkey);
  return preset ? [preset.keycap] : [{ glyph: settings.hotkey, label: "" }];
}
