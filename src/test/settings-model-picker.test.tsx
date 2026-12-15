import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { AppSettings, settingsModelPlacement } from "../components/settings/AppSettings";
import { applyInterfaceLocale } from "../i18n/locale";

const names = ["standard", "extended"].map(
  (suffix) => `DeepSeek V4 with a very long provider and model name ending in ${suffix}`,
);
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: async (command: string, args: { request: { mode: string } }) => {
    if (command === "provider_model_settings")
      return {
        settings: {
          generationProvider: "openrouter",
          generationModel: "vendor/0",
          remoteGenerationModel: "vendor/0",
          transcriptionProvider: "groq",
          providerApiKeysConfigured: {},
        },
      };
    if (command === "list_provider_models")
      return {
        models:
          args.request.mode === "generation"
            ? names.map((name, i) => ({
                id: `vendor/${i}`,
                name,
                provider: "openrouter",
                modelType: "text",
                description: "",
                capabilities: [],
                traits: [],
              }))
            : [],
      };
    if (command === "llm_providers")
      return {
        endpoints: [],
        usage: {
          notes: { kind: "openrouter" },
          activity: { kind: "none" },
          chat: { kind: "cli", id: "claude" },
        },
        cliLevels: {},
      };
    if (command === "dictation_hotkey_status") return { type: "ready", payload: {} };
    if (command === "dictation_settings") return { settings: { microphone: {} } };
    if (command === "llm_detect_clis") return [];
    return undefined;
  },
}));
afterEach(cleanup);
it.each([
  [60, 100, 900, "bottom", 480],
  [520, 560, 700, "top", 480],
  [282, 322, 620, "bottom", 282],
] as const)("positions for trigger at %i", (top, bottom, height, side, maxHeight) => {
  expect(settingsModelPlacement({ top, bottom }, height)).toEqual({ side, maxHeight });
});
it.each(["en", "pt-BR"] as const)("distinguishes long names in %s", async (locale) => {
  applyInterfaceLocale(locale);
  render(
    <AppSettings
      sourceMode="microphoneOnly"
      checkingSourceReadiness={false}
      onSourceModeChange={() => {}}
      onEnableSystemAudio={() => {}}
      activeTab="models"
      onTabChange={() => {}}
    />,
  );
  const button = await screen.findByRole("button", { name: new RegExp(names[0]) });
  fireEvent.click(button);
  const panel = screen.getByRole("dialog");
  expect(panel).toHaveClass("settings-model-popover");
  expect(panel).toHaveAttribute("data-side", "bottom");
  expect(panel.style.getPropertyValue("--model-max-height")).toBe("480px");
  for (const name of names)
    expect(within(panel).getByRole("option", { name })).toHaveTextContent(name);
  // The detail card is portaled to the body, outside the settings panel.
  fireEvent.focus(within(panel).getByRole("option", { name: names[1] }));
  const card = document.querySelector(".agent-composer-model-hovercard");
  expect(card).toHaveClass("settings-model-detail");
  expect(card?.querySelector(".agent-composer-model-detail-name")).toHaveTextContent(names[1]);
  vi.spyOn(button, "getBoundingClientRect").mockReturnValue(new DOMRect(500, 600, 340, 40));
  fireEvent.scroll(document);
  expect(panel).toHaveAttribute("data-side", "top");
});
