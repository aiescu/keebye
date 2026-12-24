// Static content for onboarding: the languages Keebye's engines speak, what
// to say in practice, and how each push-to-talk key is drawn as a keycap.

import { isCanary } from "./canary";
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

/** Match the native Canary parser, including imported locale preferences.
 * An unsupported or malformed tag must never silently become English. */
export function speechLanguage(value?: string): Language | undefined {
  const [primary, ...subtags] = (value ?? "").trim().split(/[-_]/);
  if (!/^[a-zA-Z]{2}$/.test(primary) || subtags.some(part => !/^[a-zA-Z0-9]{1,8}$/.test(part))) return;
  return LANGUAGES.find(lang => lang.code === primary.toLowerCase());
}

/** Keep the user's order, including after a locale alias is normalized. */
export function selectedLanguages(codes: string[] = []): Set<Language> {
  const selected = new Set<Language>();
  for (const code of codes) {
    const language = speechLanguage(code);
    if (language) selected.add(language);
  }
  return selected;
}

const fold = (text: string) => text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();

export function matchesLanguage(language: Language, query: string): boolean {
  const q = fold(query.trim());
  return !q || [language.name, language.native, language.code].some(field => fold(field).includes(q));
}

// Keep examples local. A profile containing a private free-text answer never
// needs to be interpolated into a prompt, or sent to a service to create one.
const examples: Record<string, string> = {
  en: "Can we meet on Friday?", ro: "Ne putem întâlni vineri?",
  bg: "Може ли да се срещнем в петък?", hr: "Možemo li se naći u petak?",
  cs: "Můžeme se sejít v pátek?", da: "Kan vi mødes på fredag?",
  nl: "Kunnen we vrijdag afspreken?", et: "Kas saame reedel kohtuda?",
  fi: "Voimmeko tavata perjantaina?", fr: "On peut se voir vendredi ?",
  de: "Können wir uns am Freitag treffen?", el: "Μπορούμε να συναντηθούμε την Παρασκευή;",
  hu: "Találkozhatunk pénteken?", it: "Possiamo vederci venerdì?",
  lv: "Vai varam tikties piektdien?", lt: "Ar galime susitikti penktadienį?",
  mt: "Nistgħu niltaqgħu l-Ġimgħa?", pl: "Możemy się spotkać w piątek?",
  pt: "Podemos encontrar-nos na sexta-feira?", ru: "Можем встретиться в пятницу?",
  sk: "Môžeme sa stretnúť v piatok?", sl: "Se lahko dobimo v petek?",
  es: "¿Podemos vernos el viernes?", sv: "Kan vi ses på fredag?",
  uk: "Можемо зустрітися в п’ятницю?",
};

// These short phrases also fit the decorative speech curve. Never copy a
// user's dictation, dictionary or free-text profile into this illustration.
const short: Record<string, [message: string, assistant: string, terminal: string]> = {
  en: ["See you soon!", "Run the tests.", "Check sign-in."],
  ro: ["Pe curând!", "Rulează testele.", "Verifică accesul."],
  bg: ["До скоро!", "Пусни тестовете.", "Провери кода."],
  hr: ["Vidimo se!", "Pokreni testove.", "Provjeri kod."],
  cs: ["Brzy na viděnou!", "Spusť testy.", "Zkontroluj kód."],
  da: ["Vi ses snart!", "Kør testene.", "Tjek koden."],
  nl: ["Tot snel!", "Voer de tests uit.", "Bekijk de code."],
  et: ["Kohtumiseni!", "Käivita testid.", "Kontrolli koodi."],
  fi: ["Nähdään pian!", "Aja testit.", "Tarkista koodi."],
  fr: ["À bientôt !", "Lance les tests.", "Vérifie le code."],
  de: ["Bis bald!", "Starte die Tests.", "Prüfe den Code."],
  el: ["Τα λέμε!", "Τρέξε τα τεστ.", "Δες τον κώδικα."],
  hu: ["Viszlát!", "Futtasd a tesztet.", "Nézd át a kódot."],
  it: ["A presto!", "Esegui i test.", "Verifica il codice."],
  lv: ["Uz drīzu redzēšanos!", "Palaid testus.", "Pārbaudi kodu."],
  lt: ["Iki greito!", "Paleisk testus.", "Patikrink kodą."],
  mt: ["Sa dalwaqt!", "Ħaddem it-testijiet.", "Iċċekkja l-kodiċi."],
  pl: ["Do zobaczenia!", "Uruchom testy.", "Sprawdź kod."],
  pt: ["Até breve!", "Executa os testes.", "Verifica o código."],
  ru: ["До встречи!", "Запусти тесты.", "Проверь код."],
  sk: ["Do skorého videnia!", "Spusti testy.", "Skontroluj kód."],
  sl: ["Se vidimo!", "Zaženi teste.", "Preveri kodo."],
  es: ["¡Hasta pronto!", "Haz las pruebas.", "Revisa el código."],
  sv: ["Vi ses snart!", "Kör testerna.", "Granska koden."],
  uk: ["До зустрічі!", "Запусти тести.", "Перевір код."],
};

export interface PracticeExample { lang: string; text: string; ribbon: string }

export function practiceExamples(settings?: Settings, engine?: string): PracticeExample[] {
  // Canary has one configured source. The multilingual engines can offer
  // examples in all chosen languages, in the order the user picked them.
  const canary = isCanary(engine ?? settings?.stt_engine);
  const languages = selectedLanguages(canary ? [settings?.stt_language ?? ""] : settings?.languages);
  if (!languages.size) languages.add(LANGUAGES[0]);
  const tasks: PracticeExample[] = [], messages: PracticeExample[] = [], replies: PracticeExample[] = [];
  for (const { code: lang } of languages) {
    const [signOff, agent, terminal] = short[lang];
    if (settings?.use_cases?.includes("agents")) {
      const text = lang === "en" ? "Review my changes and run the tests."
        : lang === "ro" ? "Verifică modificările și rulează testele." : agent;
      tasks.push({ lang, text, ribbon: agent });
    }
    if (settings?.use_cases?.includes("terminal")) {
      const text = lang === "en" ? "Compare the old and new sign-in flows."
        : lang === "ro" ? "Compară cele două metode de autentificare." : terminal;
      tasks.push({ lang, text, ribbon: terminal });
    }
    messages.push({ lang, text: examples[lang], ribbon: lang === "en" ? examples.en : signOff });
    replies.push({ lang, text: signOff, ribbon: signOff });
  }
  return tasks.length ? [...tasks, ...messages] : [...messages, ...replies];
}

export function practiceExample(settings?: Settings, engine?: string): PracticeExample {
  return practiceExamples(settings, engine)[0];
}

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

/** The key as a sentence names it. */
export function keyName(settings: Pick<Settings, "hotkey" | "custom_hotkey">): string {
  const names: Record<string, string> = isWindows()
    ? { Fn: "right Ctrl", RightCmd: "right Windows", LeftCmd: "left Windows", RightOption: "right Alt", LeftOption: "left Alt" }
    : { Fn: "Fn", RightCmd: "right Command", LeftCmd: "left Command", RightOption: "right Option", LeftOption: "left Option" };
  const name = names[settings.hotkey];
  return name ? `the ${name} key` : formatHotkey(settings);
}

export interface BoardKey { glyph: string; label?: string; hotkey?: PresetHotkey; wide?: "space" | "command" }
/** The lowest row of the keyboard, where every offered key is. */
export function boardRow(hotkey: string): BoardKey[] {
  if (isWindows()) return [
    { glyph: "Ctrl" }, { glyph: "Win", hotkey: "LeftCmd" }, { glyph: "Alt", hotkey: "LeftOption" }, { glyph: "", wide: "space" },
    { glyph: "Alt", hotkey: "RightOption" },
    // Most keyboards have no Windows key on the right.
    ...(hotkey === "RightCmd" ? [{ glyph: "Win", hotkey: "RightCmd" as const }] : []),
    { glyph: "Ctrl", hotkey: "Fn" },
  ];
  return [
    { glyph: "fn", hotkey: "Fn" }, { glyph: "⌃", label: "control" }, { glyph: "⌥", label: "option", hotkey: "LeftOption" },
    { glyph: "⌘", label: "command", hotkey: "LeftCmd", wide: "command" }, { glyph: "", wide: "space" },
    { glyph: "⌘", label: "command", hotkey: "RightCmd", wide: "command" }, { glyph: "⌥", label: "option", hotkey: "RightOption" },
  ];
}
