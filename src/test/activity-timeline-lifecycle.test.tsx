import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();

// Each `listen` resolves only when the test says so, like a Tauri listener
// still registering when its effect is torn down.
const listeners = vi.hoisted(
  () =>
    [] as {
      event: string;
      deliver: (event: { payload: unknown }) => void;
      unlisten: () => void;
      resolve: () => void;
    }[],
);

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke: async (command: string, args?: unknown) => {
    if (command === "coding_agents_blocks") return [];
    return args !== undefined ? invokeMock(command, args) : invokeMock(command);
  },
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (event: string, deliver: (event: { payload: unknown }) => void) =>
      new Promise((resolve) => {
        const unlisten = vi.fn();
        listeners.push({ event, deliver, unlisten, resolve: () => resolve(unlisten) });
      }),
  ),
  emit: vi.fn(async () => undefined),
}));

import { ActivityTimelineView } from "../components/activity-timeline/ActivityTimelineView";
import { useDayIntelligence } from "../components/activity-timeline/use-day-intelligence";
import { ActivitySettingsSection } from "../components/settings/ActivitySettingsSection";
import { applyInterfaceLocale } from "../i18n/locale";
import { ACTIVITY_STATE_EVENT } from "../lib/activity-capture";
import { ACTIVITY_TIMELINE_EVENT, type ActivityTimelineDto } from "../lib/activity-timeline";

const now = Date.now();
const readyTimeline: ActivityTimelineDto = {
  availability: "ready",
  message: null,
  captureEnabled: true,
  sessions: [
    {
      id: 101,
      appName: "Visual Studio Code",
      bundleId: "com.microsoft.VSCode",
      contextKind: "workspace",
      context: "os-clovy",
      startedAt: new Date(now - 7200_000).toISOString(),
      endedAt: new Date(now - 3600_000).toISOString(),
      durationMs: 3600_000,
      active: false,
      category: "coding",
      confidence: 0.95,
      windowTitle: "main.rs - os-clovy",
    },
  ],
  gaps: [],
  stats: { focusedMs: 3600_000, idleMs: 0, awayMs: 0, topApps: [], categories: [] },
};

async function settleListeners() {
  await act(async () => {
    for (const listener of listeners.splice(0)) listener.resolve();
    await Promise.resolve();
  });
}

function deliverTimeline(privacy = false) {
  for (const listener of listeners.filter((l) => l.event === ACTIVITY_TIMELINE_EVENT)) {
    listener.deliver({ payload: { privacy } });
  }
}

function pendingReads(command: string) {
  const reads: ((value: unknown) => void)[] = [];
  invokeMock.mockImplementation(async (cmd: string) => {
    if (cmd === command) return new Promise((resolve) => reads.push(resolve));
    if (cmd === "activity_status") {
      return { supported: true, settings: { enabled: true }, state: { kind: "active" } };
    }
  });
  return reads;
}

describe("Today view lifecycle", () => {
  beforeEach(() => {
    applyInterfaceLocale("en");
    listeners.length = 0;
    invokeMock.mockImplementation(async (command: string) =>
      command === "activity_timeline" ? readyTimeline : undefined,
    );
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.clearAllMocks();
  });

  it.each([
    "activity_timeline",
    "day_intelligence_day",
  ])("queues one %s rerun per burst and drops pending work on unmount", async (command) => {
    const reads = pendingReads(command);
    const { unmount } = render(<ActivityTimelineView />);
    const response = command === "activity_timeline" ? readyTimeline : null;
    act(() => {
      deliverTimeline();
      deliverTimeline();
      deliverTimeline();
    });
    expect(reads).toHaveLength(1);
    await act(async () => reads[0](response));
    expect(reads).toHaveLength(2);
    await act(async () => reads[1](response));
    expect(reads).toHaveLength(2);
    act(() => {
      deliverTimeline();
      deliverTimeline();
    });
    unmount();
    await act(async () => reads[2](response));
    expect(reads).toHaveLength(3);
  });

  it.each([
    "privacy",
    "policy",
  ])("coalesces timeline reads and discards the response before a %s change", async (change) => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const reads = pendingReads("activity_timeline");
    const { container } = render(<ActivityTimelineView />);
    await act(async () => reads[0](readyTimeline));
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    expect(screen.getAllByText("Visual Studio Code").length).toBeGreaterThan(0);
    act(() => {
      deliverTimeline();
      deliverTimeline();
      vi.advanceTimersByTime(30_000);
    });
    expect(reads).toHaveLength(2);
    act(() => {
      if (change === "privacy") deliverTimeline(true);
      else
        listeners
          .find((l) => l.event === ACTIVITY_STATE_EVENT)
          ?.deliver({
            payload: { supported: true, settings: { enabled: false }, state: { kind: "active" } },
          });
      deliverTimeline();
    });
    expect(reads).toHaveLength(2);
    expect(screen.queryByText("Visual Studio Code")).toBeNull();
    await act(async () => reads[1](readyTimeline));
    expect(reads).toHaveLength(3);
    expect(screen.queryByText("Visual Studio Code")).toBeNull();
    expect(container.querySelector(".timeline-loading-state")).toBeInTheDocument();
    await act(async () => reads[2]({ ...readyTimeline, sessions: [] }));
    expect(container.querySelector(".timeline-loading-state")).toBeNull();
    expect(reads).toHaveLength(3);
  });

  it("coalesces day intelligence reads across a privacy change without exposing stale data", async () => {
    const reads = pendingReads("day_intelligence_day");
    const { result } = renderHook(() => useDayIntelligence("2026-10-02"));
    const previous = { day: "2026-10-02", workstreams: [] };
    await act(async () => reads[0](previous));
    expect(result.current.data).toEqual(previous);
    act(() => {
      deliverTimeline();
      deliverTimeline();
      result.current.reload();
    });
    expect(reads).toHaveLength(2);
    act(() => {
      deliverTimeline(true);
      deliverTimeline();
    });
    expect(result.current.data).toBeNull();
    expect(reads).toHaveLength(2);
    await act(async () => reads[1](previous));
    expect(reads).toHaveLength(3);
    expect(result.current.data).toBeNull();
    expect(result.current.loaded).toBe(false);
    const fresh = { ...previous, summary: null };
    await act(async () => reads[2](fresh));
    expect(result.current.data).toEqual(fresh);
    expect(result.current.loaded).toBe(true);
    expect(reads).toHaveLength(3);
  });

  it("clears the open detail and reloads the selected period when activity policy changes", async () => {
    const status = {
      supported: true,
      settings: { enabled: true, ignoredApps: [] },
      state: { kind: "active" },
    };
    let allowed = true;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "activity_status") return status;
      if (cmd === "activity_timeline")
        return allowed ? readyTimeline : { ...readyTimeline, sessions: [] };
      if (cmd === "activity_timeline_session")
        return {
          session: readyTimeline.sessions[0],
          windows: [],
          textExcerpt: "example before exclusion",
        };
    });
    render(<ActivityTimelineView />);
    await screen.findByText("No activity saved yet");
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    fireEvent.click(screen.getAllByText("Visual Studio Code")[0]);
    expect(await screen.findByText("example before exclusion")).toBeInTheDocument();
    const listener = listeners.find((l) => l.event === ACTIVITY_STATE_EVENT);
    allowed = false;
    act(() =>
      listener?.deliver({
        payload: { ...status, settings: { enabled: true, ignoredApps: ["Visual Studio Code"] } },
      }),
    );
    await waitFor(() => expect(screen.queryByText("example before exclusion")).toBeNull());
    await waitFor(() => expect(screen.queryByText("Visual Studio Code")).toBeNull());
  });
  it("precision shows one live capture warning and opens the missing permission from Today", async () => {
    const status = {
      supported: true,
      settings: { enabled: true, captureLevel: "intelligent" },
      state: { kind: "needsPermissions", missing: ["screenRecording"] },
      permissions: { accessibility: "granted", screenRecording: "denied" },
      reason: "permissions",
      lastStoredAt: new Date(now - 60000).toISOString(),
      effectiveLevel: null,
      coverage: { eligibleMs: 100000, basicMs: 60000, contextualMs: 55000, contentMs: 40000 },
    };
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "activity_status" ? status : cmd === "activity_timeline" ? readyTimeline : undefined,
    );
    render(<ActivityTimelineView />);
    expect(await screen.findByRole("alert")).toHaveTextContent(/Screen recording/);
    expect(screen.getByText(/Basic 60%.*Content 40%/)).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "Open System Settings for Screen recording" }),
    );
    expect(invokeMock).toHaveBeenCalledWith("open_privacy_settings", {
      request: { pane: "screenRecording" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));
    await waitFor(() => expect(screen.queryByText(/Basic 60%/)).not.toBeInTheDocument());
  });
  it("keeps the same alert across heartbeats, recovers, then reports the next stall", async () => {
    const status = {
      supported: true,
      settings: { enabled: true },
      state: { kind: "error", message: "private debug detail" },
      reason: "stalled",
      coverage: { eligibleMs: 0, basicMs: 0, contextualMs: 0, contentMs: 0 },
    };
    const navigate = vi.fn();
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "activity_status" ? status : cmd === "activity_timeline" ? readyTimeline : undefined,
    );
    render(<ActivityTimelineView onNavigateToSettings={navigate} />);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("60 seconds");
    expect(screen.queryByText(/private debug detail/)).not.toBeInTheDocument();
    expect(screen.getByText("No eligible time today")).toBeInTheDocument();
    const observer = listeners.find((l) => l.event === ACTIVITY_STATE_EVENT);
    act(() => observer?.deliver({ payload: { ...status, lastTickAt: new Date().toISOString() } }));
    expect(screen.getByRole("alert")).toBe(alert);
    fireEvent.click(screen.getByRole("button", { name: /settings/i }));
    expect(navigate).toHaveBeenCalledWith("activity");
    act(() =>
      observer?.deliver({
        payload: {
          ...status,
          state: { kind: "active" },
          effectiveLevel: "basic",
          reason: "active",
        },
      }),
    );
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByText(/Current level.*Basic/)).toBeInTheDocument();
    act(() => observer?.deliver({ payload: status }));
    expect(screen.getByRole("alert")).toHaveTextContent("60 seconds");
  });

  it("shows today's last valid capture even when the timeline read is unavailable", async () => {
    const status = {
      supported: true,
      settings: { enabled: true },
      state: { kind: "keyMissing" },
      lastStoredAt: new Date().toISOString(),
    };
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "activity_status"
        ? status
        : cmd === "activity_timeline"
          ? { ...readyTimeline, availability: "keyMissing", sessions: [] }
          : undefined,
    );
    render(<ActivityTimelineView />);
    expect(await screen.findByText(/Last saved/)).toBeInTheDocument();
    expect(screen.getAllByRole("alert")).toHaveLength(1);
  });

  it("drops a timeline listener that registers after the view unmounted", async () => {
    const { unmount } = render(<ActivityTimelineView />);
    const registered = listeners.filter((entry) => entry.event === ACTIVITY_TIMELINE_EVENT);
    expect(registered.length).toBeGreaterThan(0);

    unmount();
    await settleListeners();

    for (const entry of registered) expect(entry.unlisten).toHaveBeenCalledTimes(1);
  });

  it("drops an activity state listener that registers after settings unmounted", async () => {
    const { unmount } = render(<ActivitySettingsSection />);
    const registered = listeners.filter((entry) => entry.event === ACTIVITY_STATE_EVENT);
    expect(registered).toHaveLength(1);

    unmount();
    await settleListeners();

    expect(registered[0].unlisten).toHaveBeenCalledTimes(1);
  });

  it("clears the previous day's sessions when the new day's read fails", async () => {
    render(<ActivityTimelineView />);
    fireEvent.click(await screen.findByRole("button", { name: "Sessions" }));
    expect(await screen.findAllByText("Visual Studio Code")).not.toHaveLength(0);

    invokeMock.mockImplementation(async (command: string) => {
      if (command === "activity_timeline") throw new Error("database is locked");
      return undefined;
    });
    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));

    expect(await screen.findByText(/database is locked/)).toBeInTheDocument();
    expect(screen.queryByText("Visual Studio Code")).not.toBeInTheDocument();
  });

  it("does not re-render a past day on the now tick", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    let commits = 0;
    render(
      <Profiler id="today" onRender={() => commits++}>
        <ActivityTimelineView />
      </Profiler>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Previous day" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Next day" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Sessions" }));
    await screen.findAllByText("Visual Studio Code");

    const before = commits;
    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(commits).toBe(before);
  });
});
