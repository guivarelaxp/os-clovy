import type * as TauriCore from "@tauri-apps/api/core";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof TauriCore>()),
  invoke: (command: string, args?: unknown) =>
    args !== undefined ? invokeMock(command, args) : invokeMock(command),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
  emit: vi.fn(async () => undefined),
}));

import { ActivitySettingsSection } from "../components/settings/ActivitySettingsSection";
import { AppSettings, SETTINGS_TABS } from "../components/settings/AppSettings";
import { settingsTabsForPlatform } from "../components/settings/settings-config";
import { applyInterfaceLocale } from "../i18n/locale";
import type { ActivitySettingsDto, ActivityStatusDto } from "../lib/activity-capture";
import { DEFAULT_CODING_AGENT_SOURCES } from "../lib/coding-agents";

const defaultSettings: ActivitySettingsDto = {
  enabled: false,
  secondaryMonitors: false,
  inputEvents: true,
  pauseOnProtectedVideo: true,
  ignoredApps: ["Terminal"],
  ignoredDomains: ["google.com"],
  workHours: {
    enabled: false,
    days: [1, 2, 3, 4, 5],
    start: "09:00",
    end: "18:00",
  },
  retentionDays: 30,
  daySummary: { time: "18:00" },
  notifications: {
    enabled: true,
    quietHours: { enabled: false, start: "22:00", end: "08:00" },
  },
  codingAgents: DEFAULT_CODING_AGENT_SOURCES,
};

const defaultStatus: ActivityStatusDto = {
  supported: true,
  settings: defaultSettings,
  state: { kind: "off" },
  permissions: {
    accessibility: "granted",
    screenRecording: "granted",
    inputMonitoring: "granted",
  },
  manualPause: false,
  lastFrameAt: null,
  debugExportAvailable: false,
};

describe("ActivitySettingsSection", () => {
  let currentStatus: ActivityStatusDto;

  beforeEach(() => {
    currentStatus = JSON.parse(JSON.stringify(defaultStatus));
    invokeMock.mockImplementation(async (command: string, args?: { request?: unknown }) => {
      if (command === "activity_status" || command === "activity_retry_capture") {
        return currentStatus;
      }
      if (command === "activity_retention_preview") {
        return {
          affected: 12,
          token: "reviewed",
          reduced: (args?.request as { settings: ActivitySettingsDto }).settings.retentionDays < 60,
        };
      }
      if (command === "activity_save_settings") {
        const req = args?.request as { settings: ActivitySettingsDto };
        currentStatus = { ...currentStatus, settings: req.settings };
        return currentStatus;
      }
      if (command === "activity_set_paused") {
        const req = args?.request as { paused: boolean };
        currentStatus = {
          ...currentStatus,
          manualPause: req.paused,
          state: req.paused ? { kind: "paused", reason: "manual" } : { kind: "active" },
        };
        return currentStatus;
      }
      if (command === "activity_request_permission") {
        return currentStatus;
      }
      if (command === "open_privacy_settings") {
        return undefined;
      }
      if (command === "activity_recreate_database") {
        currentStatus = { ...currentStatus, state: { kind: "off" } };
        return currentStatus;
      }
      if (command === "activity_debug_export") {
        return {
          path: "/Users/test/activity.sqlite3.export",
          frames: 42,
          secondaryFrames: 5,
          inputEvents: 120,
          pauses: 2,
        };
      }
      if (command === "dictation_capabilities") {
        return {
          capabilities: {
            available: false,
            platform: "unsupported",
            shortcuts: false,
            paste: false,
            microphoneSelection: false,
            accessibilityPermission: false,
            systemAudio: false,
          },
        };
      }
      if (command === "dictation_settings") {
        return {
          settings: {
            language: "en",
            microphone: {},
            style: "standard",
            pushToTalkShortcut: { modifiers: {} },
            toggleShortcut: { modifiers: {} },
          },
        };
      }
      if (command === "autostart_supported" || command === "autostart_enabled") {
        return false;
      }
      return undefined;
    });
  });

  afterEach(() => {
    cleanup();
    applyInterfaceLocale("en");
    vi.clearAllMocks();
  });

  it("compares a selected Trace file, cancels without writes, confirms and undoes one batch", async () => {
    const user = userEvent.setup();
    currentStatus.settings.enabled = true;
    let added = false;
    const actions: string[] = [];
    const original = invokeMock.getMockImplementation();
    invokeMock.mockImplementation(async (cmd, args) => {
      if (cmd !== "activity_trace") return original?.(cmd, args);
      const r = args.request;
      actions.push(r.action);
      if (r.action === "list")
        return added
          ? [{ id: "batch", fromMs: 1797206400000, toMs: 1797210000000, seconds: 300 }]
          : [];
      if (r.action === "undo" && r.id === "batch") {
        added = false;
        return { removed: true };
      }
      if (
        !r.csv?.includes("dev.code") ||
        !r.timeZone ||
        !r.from ||
        !r.to ||
        r.device !== "Device A"
      )
        throw Error("selection");
      if (r.action === "preview")
        return {
          token: "reviewed",
          apps: [{ id: "code", app: "Código, IDE", agreeSeconds: 600, differSeconds: 30 }],
          recoverableSeconds: 300,
          overlapSeconds: 30,
          errors: 2,
          duplicates: 1,
          denied: 1,
        };
      if (r.action === "confirm" && r.token === "reviewed") {
        added = true;
        return { id: "batch", addedSeconds: 300 };
      }
      throw Error("unexpected");
    });
    render(<ActivitySettingsSection />);
    const chooser = await screen.findByRole("button", { name: "Choose CSV" });
    const file = new File(
      [
        'start,end,seconds,app,bundle_id,title,path,url,tags\n2026-12-13T23:55:00Z,2026-12-14T00:10:00Z,900,"Código, IDE",dev.code,Title,,,',
      ],
      "sample.csv",
      { type: "text/csv" },
    );
    async function preview() {
      await user.upload(screen.getByLabelText("Trace CSV"), file);
      const device = await screen.findByLabelText("Device");
      await user.type(device, "Device A");
      const compare = screen.getByRole("button", { name: "Compare" });
      compare.focus();
      await user.keyboard("{Enter}");
      expect(await screen.findByText("Código, IDE")).toBeVisible();
      expect(screen.getByText(/300 s/)).toBeVisible();
    }
    await preview();
    await user.keyboard("{Escape}");
    expect(chooser).toHaveFocus();
    expect(actions.filter((a) => a !== "list")).toEqual(["preview"]);
    await preview();
    await user.click(screen.getByRole("button", { name: "Import batch" }));
    const undo = await screen.findByRole("button", { name: /Undo batch/ });
    undo.focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(undo).not.toBeInTheDocument());
    expect(actions.filter((a) => a !== "list")).toEqual(["preview", "preview", "confirm", "undo"]);
    expect(chooser).toHaveFocus();
  });

  it("retention stage5 previews a shorter layer, cancels and confirms by keyboard", async () => {
    const user = userEvent.setup();
    render(<ActivitySettingsSection />);
    const structured = await screen.findByRole("combobox", { name: "Structured activity" });
    await user.selectOptions(structured, "7");
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveClass("retention-dialog");
    expect(dialog).toHaveTextContent("12");
    await user.keyboard("{Escape}");
    expect(structured).toHaveValue("30");
    expect(currentStatus.settings.retentionDays).toBe(30);
    await user.selectOptions(structured, "7");
    await user.click(await screen.findByRole("button", { name: "Shorten retention" }));
    await waitFor(() => expect(structured).toHaveValue("7"));
    expect(currentStatus.settings.retentionDays).toBe(30);
    expect(currentStatus.settings.ignoredApps).toEqual(["Terminal"]);
    expect(screen.getByRole("combobox", { name: "Daily summaries" })).toHaveValue("30");
  });

  it("keeps visibility and audio opt-in independent and preserves exclusions", async () => {
    const user = userEvent.setup();
    render(<ActivitySettingsSection />);
    const audio = await screen.findByRole("switch", { name: "Audio activity by app" });
    expect(audio).toHaveAttribute("aria-checked", "false");
    await user.click(audio);
    expect(currentStatus.settings.audioActivity).toBe(true);
    expect(screen.getByRole("switch", { name: "Window visibility" })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    expect(currentStatus.settings.ignoredApps).toEqual(["Terminal"]);
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd.includes("record"))).toHaveLength(0);
  });

  it("precision changes levels by keyboard and keeps the lower level opt-in independent", async () => {
    const user = userEvent.setup();
    render(<ActivitySettingsSection />);
    const level = await screen.findByRole("button", { name: "Basic" });
    level.focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(currentStatus.settings.captureLevel).toBe("basic"));
    expect(screen.queryByText("Choose fields")).not.toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Allow a lower level" })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    expect(currentStatus.settings.ignoredDomains).toEqual(["google.com"]);
  });

  it("precision lets the owner retry a key failure without resetting history", async () => {
    currentStatus = {
      ...currentStatus,
      settings: { ...defaultSettings, enabled: true },
      state: { kind: "keyMissing" },
    };
    render(<ActivitySettingsSection />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry capture" }));
    expect(invokeMock).toHaveBeenCalledWith("activity_retry_capture");
    expect(invokeMock).not.toHaveBeenCalledWith("activity_recreate_database");
  });

  it("keeps the saved time without offering pause when capture is off", async () => {
    Object.assign(currentStatus, { lastStoredAt: "2026-12-14T15:28:11.854558Z" });
    render(<ActivitySettingsSection />);
    expect(await screen.findByText(/Last saved/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Pause capture|Pause for/ })).toBeNull();
  });

  it("distinguishes unreadable history from an empty installation", async () => {
    Object.assign(currentStatus, { storedUnavailable: true });
    render(<ActivitySettingsSection />);
    expect(await screen.findByText("Last saved time unavailable")).toBeInTheDocument();
    expect(screen.queryByText("No activity saved yet")).toBeNull();
  });

  it.each([
    ["en", /Basic 0\.1%.*Contextual <0\.1%.*Content 0%/],
    ["pt-BR", /Básica 0,1%.*Contextual <0,1%.*Conteúdo 0%/],
  ] as const)("shows even a short interval of positive coverage in %s", async (locale, label) => {
    applyInterfaceLocale(locale);
    Object.assign(currentStatus, {
      coverage: { eligibleMs: 56209428, basicMs: 33840, contextualMs: 1, contentMs: 0 },
    });
    render(<ActivitySettingsSection />);
    expect(await screen.findByText(label)).toBeInTheDocument();
  });

  it("precision shows the effective level, preserves exclusions and offers a timed pause", async () => {
    Object.assign(currentStatus, {
      settings: {
        ...defaultSettings,
        enabled: true,
        captureLevel: "intelligent",
        allowContinuity: true,
      },
      state: { kind: "active" },
      effectiveLevel: "contextual",
      reason: "degraded",
      permissions: { ...defaultStatus.permissions, screenRecording: "denied" },
      coverage: { eligibleMs: 100000, basicMs: 60000, contextualMs: 60000, contentMs: 40000 },
    });
    render(<ActivitySettingsSection />);
    expect(await screen.findByText(/Current level.*Contextual/)).toBeInTheDocument();
    expect(screen.getByText(/Basic 60%.*Contextual 60%.*Content 40%/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("switch", { name: "Allow a lower level" }));
    await waitFor(() =>
      expect(currentStatus.settings).toMatchObject({
        ignoredApps: ["Terminal"],
        allowContinuity: false,
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Pause for 15 minutes" }));
    expect(invokeMock).toHaveBeenCalledWith("activity_set_paused", {
      request: { paused: true, minutes: 15 },
    });
    expect(await screen.findByRole("button", { name: "Resume capture" })).toBeEnabled();
  });

  it("shows missing permissions with request and open-settings buttons and needs-permissions state", async () => {
    currentStatus = {
      ...currentStatus,
      settings: { ...defaultSettings, enabled: true },
      state: {
        kind: "needsPermissions",
        missing: ["accessibility", "screenRecording"],
      },
      permissions: {
        accessibility: "denied",
        screenRecording: "notDetermined",
        inputMonitoring: "notDetermined",
      },
    };

    render(<ActivitySettingsSection />);

    await waitFor(() => {
      expect(
        screen.getByText(/Needs permissions: Accessibility, Screen recording/),
      ).toBeInTheDocument();
    });

    const requestButtons = screen.getAllByRole("button", { name: /^Request/ });
    expect(requestButtons).toHaveLength(3);

    const openSettingsButtons = screen.getAllByRole("button", { name: /^Open System Settings/ });
    expect(openSettingsButtons).toHaveLength(3);

    // Request accessibility
    fireEvent.click(screen.getByRole("button", { name: "Request Accessibility permission" }));
    expect(invokeMock).toHaveBeenCalledWith("activity_request_permission", {
      request: { permission: "accessibility" },
    });

    // Open accessibility settings
    fireEvent.click(screen.getByRole("button", { name: "Open System Settings for Accessibility" }));
    expect(invokeMock).toHaveBeenCalledWith("open_privacy_settings", {
      request: { pane: "accessibility" },
    });

    // Request screen recording
    fireEvent.click(screen.getByRole("button", { name: "Request Screen recording permission" }));
    expect(invokeMock).toHaveBeenCalledWith("activity_request_permission", {
      request: { permission: "screenRecording" },
    });

    // Open screen recording settings
    fireEvent.click(
      screen.getByRole("button", { name: "Open System Settings for Screen recording" }),
    );
    expect(invokeMock).toHaveBeenCalledWith("open_privacy_settings", {
      request: { pane: "screenRecording" },
    });

    // Request input monitoring
    fireEvent.click(screen.getByRole("button", { name: "Request Input monitoring permission" }));
    expect(invokeMock).toHaveBeenCalledWith("activity_request_permission", {
      request: { permission: "inputMonitoring" },
    });

    // Open input monitoring settings
    fireEvent.click(
      screen.getByRole("button", { name: "Open System Settings for Input monitoring" }),
    );
    expect(invokeMock).toHaveBeenCalledWith("open_privacy_settings", {
      request: { pane: "inputMonitoring" },
    });
  });

  it("enabling capture sends enabled: true in saved settings", async () => {
    render(<ActivitySettingsSection />);

    await waitFor(() => {
      expect(screen.getByRole("switch", { name: "Capture activity" })).toBeInTheDocument();
    });

    const captureSwitch = screen.getByRole("switch", { name: "Capture activity" });
    expect(captureSwitch).toHaveAttribute("aria-checked", "false");

    fireEvent.click(captureSwitch);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_save_settings", {
        request: {
          settings: expect.objectContaining({ enabled: true }),
        },
      });
    });
  });

  it("pause/resume calls activity_set_paused", async () => {
    currentStatus = {
      ...currentStatus,
      settings: { ...defaultSettings, enabled: true },
      state: { kind: "active" },
      manualPause: false,
    };

    render(<ActivitySettingsSection />);

    const pauseButton = await screen.findByRole("button", { name: "Pause capture" });
    expect(pauseButton).toBeEnabled();

    fireEvent.click(pauseButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_set_paused", {
        request: { paused: true },
      });
    });

    // Now resume
    const resumeButton = await screen.findByRole("button", { name: "Resume capture" });
    fireEvent.click(resumeButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_set_paused", {
        request: { paused: false },
      });
    });
  });

  it("offers a manual pause, not a no-op resume, while paused automatically", async () => {
    currentStatus = {
      ...currentStatus,
      settings: { ...defaultSettings, enabled: true },
      state: { kind: "paused", reason: "workHours" },
      manualPause: false,
    };

    render(<ActivitySettingsSection />);

    const pauseButton = await screen.findByRole("button", { name: "Pause capture" });
    expect(screen.queryByRole("button", { name: "Resume capture" })).toBeNull();
    fireEvent.click(pauseButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_set_paused", {
        request: { paused: true },
      });
    });
    expect(invokeMock).not.toHaveBeenCalledWith("activity_set_paused", {
      request: { paused: false },
    });
  });

  it("requires confirmation before activity_recreate_database in key-missing flow", async () => {
    currentStatus = {
      ...currentStatus,
      state: { kind: "keyMissing" },
    };

    render(<ActivitySettingsSection />);

    const recreateButton = await screen.findByRole("button", { name: "Recreate database" });
    expect(recreateButton).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("activity_recreate_database");

    fireEvent.click(recreateButton);

    // Confirmation dialog appears
    const confirmButton = await screen.findByRole("button", { name: "Recreate" });
    expect(confirmButton).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("activity_recreate_database");

    fireEvent.click(confirmButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_recreate_database");
    });
  });

  it("normalizes ignored domain input https://www.YouTube.com/watch to youtube.com", async () => {
    const user = userEvent.setup();
    render(<ActivitySettingsSection />);

    const domainInput = await screen.findByRole("textbox", { name: "Ignored domains" });
    await user.type(domainInput, "https://www.YouTube.com/watch");

    const addDomainButton = screen.getByRole("button", { name: "Add domain" });
    await user.click(addDomainButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_save_settings", {
        request: {
          settings: expect.objectContaining({
            ignoredDomains: ["google.com", "youtube.com"],
          }),
        },
      });
    });
  });

  it("does not add duplicate app twice", async () => {
    const user = userEvent.setup();
    render(<ActivitySettingsSection />);

    const appInput = await screen.findByRole("textbox", { name: "Ignored applications" });
    await user.type(appInput, "terminal"); // "Terminal" already in defaultSettings

    const addAppButton = screen.getByRole("button", { name: "Add application" });
    await user.click(addAppButton);

    // Should NOT call activity_save_settings because terminal is already ignored
    expect(invokeMock).not.toHaveBeenCalledWith("activity_save_settings", expect.anything());
  });

  it("saves the right values for work-hours weekday toggle and retention", async () => {
    render(<ActivitySettingsSection />);

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Sat" })).toBeInTheDocument();
    });

    // Toggle Saturday (day 6)
    fireEvent.click(screen.getByRole("button", { name: "Sat" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_save_settings", {
        request: {
          settings: expect.objectContaining({
            workHours: expect.objectContaining({
              days: [1, 2, 3, 4, 5, 6],
            }),
          }),
        },
      });
    });

    // Change retention days
    const retentionInput = screen.getByRole("spinbutton", { name: "Retention days" });
    fireEvent.change(retentionInput, { target: { value: "60" } });
    fireEvent.blur(retentionInput);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_save_settings", {
        request: {
          settings: expect.objectContaining({
            retentionDays: 60,
          }),
          token: "reviewed",
        },
      });
    });
  });

  it("hides debug export button unless debugExportAvailable is true", async () => {
    currentStatus = { ...currentStatus, debugExportAvailable: false };
    const { unmount } = render(<ActivitySettingsSection />);

    await waitFor(() => {
      expect(screen.getByRole("switch", { name: "Capture activity" })).toBeInTheDocument();
    });

    expect(
      screen.queryByRole("button", { name: "Export diagnostic data" }),
    ).not.toBeInTheDocument();
    unmount();

    // Now with debugExportAvailable: true
    currentStatus = { ...currentStatus, debugExportAvailable: true };
    render(<ActivitySettingsSection />);

    const exportButton = await screen.findByRole("button", { name: "Export diagnostic data" });
    expect(exportButton).toBeInTheDocument();

    fireEvent.click(exportButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("activity_debug_export");
      expect(
        screen.getByText(/Exported to \/Users\/test\/activity.sqlite3.export/),
      ).toBeInTheDocument();
    });
  });

  it("renders the tab label Atividade in pt-BR", () => {
    applyInterfaceLocale("pt-BR");
    expect(SETTINGS_TABS.find((tab) => tab.id === "activity")?.label).toBe("Atividade");
  });

  it("hides permissions section on Windows (non-macOS) platform", async () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "Win32",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      });

      render(<ActivitySettingsSection />);

      await waitFor(() => {
        expect(screen.getByRole("switch", { name: "Capture activity" })).toBeInTheDocument();
      });

      expect(screen.queryByRole("heading", { name: "Permissions" })).not.toBeInTheDocument();
      expect(screen.queryByText("Accessibility")).not.toBeInTheDocument();
      expect(screen.queryByText("Screen recording")).not.toBeInTheDocument();
      expect(screen.queryByText("Input monitoring")).not.toBeInTheDocument();
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });

  it("renders permissions section on macOS platform", async () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "MacIntel",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
      });

      render(<ActivitySettingsSection />);

      await waitFor(() => {
        expect(screen.getByRole("switch", { name: "Capture activity" })).toBeInTheDocument();
      });

      expect(screen.getByRole("heading", { name: "Permissions" })).toBeInTheDocument();
      expect(screen.getByText("Accessibility")).toBeInTheDocument();
      expect(screen.getByText("Screen recording")).toBeInTheDocument();
      expect(screen.getByText("Input monitoring")).toBeInTheDocument();
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });

  it("shows Activity tab in AppSettings on Windows when activity is supported", async () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "Win32",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      });

      currentStatus = { ...currentStatus, supported: true };

      render(
        <AppSettings
          sourceMode="microphoneOnly"
          checkingSourceReadiness={false}
          onSourceModeChange={() => {}}
          onEnableSystemAudio={() => {}}
        />,
      );

      await waitFor(() => {
        expect(screen.getByRole("tab", { name: "Activity" })).toBeInTheDocument();
      });
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });

  it("hides Activity tab in AppSettings when activity is unsupported", async () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "Win32",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      });

      currentStatus = { ...currentStatus, supported: false };

      render(
        <AppSettings
          sourceMode="microphoneOnly"
          checkingSourceReadiness={false}
          onSourceModeChange={() => {}}
          onEnableSystemAudio={() => {}}
        />,
      );

      await waitFor(() => {
        expect(screen.queryByRole("tab", { name: "Activity" })).not.toBeInTheDocument();
      });
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });

  it("filters activity tab by supported status instead of isMacLikePlatform", () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "Win32",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      });

      const tabsSupported = settingsTabsForPlatform(true);
      expect(tabsSupported.some((t) => t.id === "activity")).toBe(true);
      expect(tabsSupported.some((t) => t.id === "mcp")).toBe(true);
      const tabsUnsupported = settingsTabsForPlatform(false);
      expect(tabsUnsupported.some((t) => t.id === "activity")).toBe(false);
      expect(tabsUnsupported.some((t) => t.id === "mcp")).toBe(false);
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });

  it("preserves OS-context invariant on Windows for activity settings in English", async () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "Win32",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      });

      const { container } = render(<ActivitySettingsSection />);

      await waitFor(() => {
        expect(screen.getByRole("switch", { name: "Capture activity" })).toBeInTheDocument();
      });

      expect(container.textContent).not.toMatch(/\b(Mac|macOS)\b/i);
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });

  it("preserves OS-context invariant on Windows for activity settings in Portuguese", async () => {
    const originalPlatform = navigator.platform;
    const originalUserAgent = navigator.userAgent;

    try {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => "Win32",
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      });

      applyInterfaceLocale("pt-BR");
      const { container } = render(<ActivitySettingsSection />);

      await waitFor(() => {
        expect(screen.getByRole("switch", { name: "Capturar atividade" })).toBeInTheDocument();
      });

      expect(container.textContent).not.toMatch(/\b(Mac|macOS)\b/i);
    } finally {
      Object.defineProperty(navigator, "platform", {
        configurable: true,
        get: () => originalPlatform,
      });
      Object.defineProperty(navigator, "userAgent", {
        configurable: true,
        get: () => originalUserAgent,
      });
    }
  });
});
