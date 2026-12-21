// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { LANGUAGES, practiceExample, speechLanguage } from "../src/onboarding-data";
import { selectSpeechEngine } from "../src/speech-language";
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

  it("uses a saved Canary locale in practice instead of the first profile language", () => {
    const settings = { languages: ["en"], stt_language: " RO-md " } as Settings;
    expect(practiceExample(settings, "canary").lang).toBe("ro");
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
