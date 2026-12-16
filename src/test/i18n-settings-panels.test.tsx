import { afterEach, describe, expect, it } from "vitest";
import { applyInterfaceLocale } from "../i18n/locale";
import { contextLabel, modelSpecEntries } from "../components/settings/ModelPickerDialog";

afterEach(() => {
  applyInterfaceLocale("en");
});

describe("settings panels in pt-BR", () => {
  it("formats model context and spec labels with Portuguese words and digits", () => {
    const model = {
      provider: "openrouter",
      id: "test-model",
      name: "Test model",
      modelType: "text",
      traits: [],
      capabilities: [],
      contextTokens: 1_500_000,
    };
    expect(contextLabel(model)).toBe("1.5M context");

    applyInterfaceLocale("pt-BR");
    expect(contextLabel(model)).toBe("Contexto de 1,5M");
    expect(modelSpecEntries(model)).toContainEqual({ label: "Contexto", value: "1,5M tokens" });
  });
});
