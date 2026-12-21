import { speechLanguage } from "./onboarding-data";
import type { Settings } from "./settings-types";

type Speech = Pick<Settings, "stt_engine" | "stt_language" | "translate_to_english">;

export function canTranslate(settings: Speech): boolean {
  const source = speechLanguage(settings.stt_language);
  return settings.stt_engine === "canary" && source !== undefined && source.code !== "en";
}

/** One atomic engine/source edit. Preserve translation only when it was
 * already meaningful and the new source still supports it. Access checks
 * are separate, so losing Pro cannot erase a retained preference. */
export function selectSpeechEngine(settings: Speech, engine: string, language = settings.stt_language): void {
  const source = speechLanguage(language);
  if (engine === "canary" && !source) throw new Error("Choose a supported spoken language for Canary.");
  const translating = settings.translate_to_english && canTranslate(settings);
  if (source && (settings.stt_engine === "canary" || engine === "canary")) settings.stt_language = source.code;
  settings.stt_engine = engine;
  settings.translate_to_english = translating && canTranslate(settings);
}
