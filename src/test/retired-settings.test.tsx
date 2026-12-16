import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppSettings } from "../components/settings/AppSettings";
import type { SettingsTab } from "../components/settings/settings-config";
import { applyInterfaceLocale } from "../i18n/locale";
import { representativeConnectorPolicy } from "./fixtures/connector-policy";

// An older profile/backend can still contain media settings. Opening Models
// must neither expose those choices nor use them to request media catalogs.
const legacySettings = {
  transcriptionProvider: "groq",
  transcriptionModel: "whisper-large-v3",
  generationModel: "z-ai/glm-5.2",
  imageModel: "fal-ai/flux/dev",
  videoModel: "fal-ai/wan/v2.2-a14b/text-to-video",
  providerApiKeysConfigured: { groq: true, openrouter: false, fal: true, tavily: false },
};

const invokeMock = vi.fn(async (command: string, args?: { request?: { mode?: string } }) => {
  switch (command) {
    case "dictation_settings":
      return { settings: { cleanupEnabled: false } };
    case "dictation_hotkey_status":
      return { type: "ready" };
    case "dictation_helper_command":
      return undefined;
    case "provider_model_settings":
      return { settings: legacySettings, effectiveSettings: legacySettings };
    case "list_provider_models":
      return { mode: args?.request?.mode, models: [] };
    case "llm_providers":
      return {
        usage: {
          chat: { kind: "cli", id: "claude" },
          notes: { kind: "openrouter" },
          activity: { kind: "none" },
        },
        endpoints: [],
        cliLevels: {},
      };
    case "connectors_list":
      return [
        {
          accountId: "notion-hosted-mcp",
          provider: "notion",
          email: "Notion",
          scopes: [],
          status: "connected",
          workspaceName: null,
          workspaceUrlKey: null,
          selectedTeams: [],
        },
      ];
    case "connectors_policy":
      return representativeConnectorPolicy();
    case "llm_detect_clis":
      return [];
    default:
      throw new Error(`Unavailable test command: ${command}`);
  }
});

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke: (command: string, args?: { request?: { mode?: string } }) => invokeMock(command, args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
  emit: vi.fn(async () => undefined),
}));

function renderSettings(activeTab?: SettingsTab) {
  return render(
    <AppSettings
      sourceMode="microphoneOnly"
      checkingSourceReadiness={false}
      onSourceModeChange={() => {}}
      onEnableSystemAudio={() => {}}
      activeTab={activeTab}
      onTabChange={activeTab ? () => {} : undefined}
    />,
  );
}

describe("settings after the internal chat retirement", () => {
  beforeEach(() => {
    applyInterfaceLocale("en");
    invokeMock.mockClear();
  });

  afterEach(() => {
    cleanup();
    applyInterfaceLocale("en");
  });

  it.each(["agent", "memory", "skills"])("opens General for an old %s destination", (target) => {
    renderSettings(target as SettingsTab);
    expect(screen.queryByText(/routine sounds/i)).toBeNull();
    expect(screen.queryByRole("tab", { name: "Memory" })).toBeNull();
    expect(screen.getByRole("heading", { name: "General" })).toBeInTheDocument();
    expect(screen.getByRole("tabpanel")).toHaveAttribute("id", "settings-panel-general");
    expect(screen.queryByRole("heading", { name: "Agent" })).not.toBeInTheDocument();
  });

  it("keeps only native connectors in Plugins", async () => {
    const user = userEvent.setup();
    renderSettings();
    expect(screen.queryByRole("tab", { name: "Agent" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Plugins" }));
    expect(await screen.findByRole("button", { name: "Disconnect Notion" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Add server" })).toBeNull();
    expect(
      screen.queryByText(/Skills|Custom servers|Advanced|Computer use|Browser use/),
    ).toBeNull();
    expect(invokeMock.mock.calls.flat().join(" ")).not.toMatch(
      /list_agent_skills|list_agent_mcp_servers/,
    );
  });

  it("does not offer media models or load their catalogs from older settings", async () => {
    const user = userEvent.setup();
    renderSettings("models");
    await user.click(screen.getByRole("button", { name: "More options for text" }));
    expect(await screen.findByLabelText(/groq api key/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/openrouter api key/i)).toBeInTheDocument();
    expect(screen.queryByLabelText(/fal api key/i)).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Image and video" })).not.toBeInTheDocument();
    const modes = invokeMock.mock.calls
      .filter(([command]) => command === "list_provider_models")
      .map(([, args]) => args?.request?.mode);
    expect(new Set(modes)).toEqual(new Set(["transcription", "generation"]));
  });

  it("offers Notes, Activity and dictation cleanup without a chat selector", async () => {
    renderSettings("models");
    expect(await screen.findByRole("combobox", { name: "Notes" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Activity" })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Clean up dictation text" })).not.toBeChecked();
    expect(screen.queryByRole("combobox", { name: "Default agent CLI" })).not.toBeInTheDocument();
  });

  it("recovers the retired destination without routine sounds in Portuguese", () => {
    applyInterfaceLocale("pt-BR");
    renderSettings("agent" as SettingsTab);
    expect(screen.getByRole("heading", { name: "Geral" })).toBeInTheDocument();
    expect(screen.queryByRole("switch", { name: "Reproduzir sons das rotinas" })).toBeNull();
  });
});
