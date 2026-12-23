import { isCanary } from "./canary";
import { speechLanguage } from "./onboarding-data";
import type { Settings } from "./settings-types";

type Speech = Pick<Settings, "stt_engine" | "stt_language" | "translate_to_english">;

export function sameSpeechSelection(a: Speech, b: Speech): boolean {
  return a.stt_engine === b.stt_engine && a.stt_language === b.stt_language
    && a.translate_to_english === b.translate_to_english;
}

export function canTranslate(settings: Speech): boolean {
  const source = speechLanguage(settings.stt_language);
  return isCanary(settings.stt_engine) && source !== undefined && source.code !== "en";
}

/** One atomic engine/source edit. Preserve translation only when it was
 * already meaningful and the new source still supports it. Access checks
 * are separate, so losing Pro cannot erase a retained preference. */
export function selectSpeechEngine(settings: Speech, engine: string, language = settings.stt_language): void {
  const source = speechLanguage(language);
  if (isCanary(engine) && !source) throw new Error("Choose a supported spoken language for Canary.");
  const translating = settings.translate_to_english && canTranslate(settings);
  if (source && (isCanary(settings.stt_engine) || isCanary(engine))) settings.stt_language = source.code;
  settings.stt_engine = engine;
  settings.translate_to_english = translating && canTranslate(settings);
}
