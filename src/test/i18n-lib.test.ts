import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { applyInterfaceLocale } from "../i18n/locale";
import { LANGUAGE_OPTIONS, languageLabel } from "../lib/dictation-languages";
import { FONT_SCALE_PRESETS } from "../lib/font-scale";

const EXPECTED_LANGUAGE_VALUES = [
  "",
  "en",
  "ar",
  "zh",
  "nl",
  "fr",
  "de",
  "hi",
  "id",
  "it",
  "ja",
  "ko",
  "no",
  "pl",
  "pt",
  "ru",
  "es",
  "sv",
  "th",
  "tr",
  "uk",
  "vi",
];

describe("lib copy in English (default)", () => {
  it("keeps the original English labels", () => {
    expect(languageLabel("pt")).toBe("Portuguese");
    expect(LANGUAGE_OPTIONS[0].label).toBe("Auto-detect");
    expect(FONT_SCALE_PRESETS.map((preset) => preset.label)).toEqual([
      "Default",
      "Large",
      "Larger",
    ]);
  });
});

describe("lib copy in Brazilian Portuguese", () => {
  beforeEach(() => applyInterfaceLocale("pt-BR"));
  afterEach(() => applyInterfaceLocale("en"));

  it("translates dictation language names while the language codes stay unchanged", () => {
    expect(LANGUAGE_OPTIONS.map((option) => option.value)).toEqual(EXPECTED_LANGUAGE_VALUES);
    expect(LANGUAGE_OPTIONS[0].label).toBe("Detectar automaticamente");
    expect(languageLabel("pt")).toBe("Português");
    expect(languageLabel("de")).toBe("Alemão");
    expect(languageLabel("en")).toBe("Inglês");
    // Unknown codes still echo the raw value.
    expect(languageLabel("xx")).toBe("xx");
  });

  it("follows a language switch without re-importing", () => {
    applyInterfaceLocale("en");
    expect(languageLabel("es")).toBe("Spanish");
    applyInterfaceLocale("pt-BR");
    expect(languageLabel("es")).toBe("Espanhol");
    expect(FONT_SCALE_PRESETS.map((preset) => preset.label)).toEqual(["Padrão", "Grande", "Maior"]);
  });
});
