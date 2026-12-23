// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { LANGUAGES, practiceExample, speechLanguage } from "../src/onboarding-data";
import { canTranslate, selectSpeechEngine } from "../src/speech-language";
import type { Settings } from "../src/settings-types";

describe("speech language preferences", () => {
  it("uses the same 25 primary codes and regional forms as Canary", () => {
    expect(LANGUAGES).toHaveLength(25);
    for (const language of LANGUAGES) {
      expect(speechLanguage(language.code)).toBe(language);
      expect(speechLanguage(language.code.toUpperCase())).toBe(language);
    }
    for (const code of ["ro-RO", "RO", " ro_MD ", "ro-Latn-RO"]) {
      expect(speechLanguage(code)?.code).toBe("ro");
    }
    expect(speechLanguage("PT_br")?.code).toBe("pt");
  });

  it.each(["", "auto", "ja-JP", "ro-", "ro--RO", "ro en", "en/ro", "ro_123456789", "ro-ă", "en_US.UTF-8"])(
    "does not silently treat an unsupported source %s as English", code => {
      expect(speechLanguage(code)).toBeUndefined();
    });

  it.each(["canary", "canary_202612"])("uses a saved %s locale in practice instead of the first profile language", engine => {
    const settings = { languages: ["en"], stt_language: " RO-md " } as Settings;
    expect(practiceExample(settings, engine).lang).toBe("ro");
  });

  it("preserves the source and translation across Canary builds for all 25 languages", () => {
    for (const { code } of LANGUAGES) {
      const s = { stt_engine: "canary", stt_language: code.toUpperCase(), translate_to_english: true };
      for (const engine of ["canary_202612", "canary"]) {
        selectSpeechEngine(s, engine);
        expect(s).toEqual({ stt_engine: engine, stt_language: code, translate_to_english: code !== "en" });
        expect(canTranslate(s)).toBe(code !== "en");
      }
    }
  });

  it("rejects an invalid December source atomically and never assumes a future build can translate", () => {
    const s = { stt_engine: "canary", stt_language: "ro", translate_to_english: true };
    expect(() => selectSpeechEngine(s, "canary_202612", "auto")).toThrow(/spoken language/);
    expect(s).toEqual({ stt_engine: "canary", stt_language: "ro", translate_to_english: true });
    selectSpeechEngine(s, "canary_202612_preview");
    expect(canTranslate(s)).toBe(false);
    expect(s.translate_to_english).toBe(false);
  });

  it("switches engines without reviving an old translation or forgetting the source", () => {
    const s = { stt_engine: "canary", stt_language: "ro-RO", translate_to_english: true };
    selectSpeechEngine(s, "parakeet_int8");
    expect(s.translate_to_english).toBe(false);
    expect(s.stt_language).toBe("ro");
    s.translate_to_english = true; // Imported profile from an earlier client.
    selectSpeechEngine(s, "canary");
    expect(s.translate_to_english).toBe(false);
    expect(s.stt_language).toBe("ro");
  });

  it("preserves valid paid settings on a no-op selection", () => {
    const s = { stt_engine: "canary", stt_language: "ro", translate_to_english: true };
    selectSpeechEngine(s, "canary");
    expect(s.translate_to_english).toBe(true);
  });
});
