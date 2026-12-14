import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke: (command: string, args?: unknown) =>
    args !== undefined ? invokeMock(command, args) : invokeMock(command),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
  emit: vi.fn(async () => undefined),
}));

import { ActivityTimelineView } from "../components/activity-timeline/ActivityTimelineView";
import { DaySummaryPanel } from "../components/activity-timeline/DaySummaryPanel";
import { DaySummarySettingsSection } from "../components/settings/DaySummarySettingsSection";
import { applyInterfaceLocale } from "../i18n/locale";
import { DEFAULT_ACTIVITY_SETTINGS } from "../lib/activity-capture";
import type { ActivityTimelineDto } from "../lib/activity-timeline";
import { type DayIntelligenceDto, requestTodayOpen } from "../lib/day-intelligence";

const DAY = "2026-10-04";

const readyDay: DayIntelligenceDto = {
  availability: "ready",
  day: DAY,
  provider: "ready",
  embedder: "ready",
  running: false,
  summaryTime: "18:00",
  summary: {
    day: DAY,
    headline: "A day focused on the login fix",
    narrative: "Fixed the login redirect and joined the Weekly sync meeting.",
    insights: [{ title: "Long focus", text: "Most of the day went into one workstream." }],
    standup: {
      done: ["Fixed the login redirect (KAN-123)", "Reviewed the pagination PR"],
      inProgress: ["Release notes"],
      blockers: [],
    },
    hoursCovered: 2,
    locale: "en",
    provider: "cli:claude",
    trigger: "manual",
    generatedAt: "2026-10-04T21:00:00.000000Z",
  },
  workstreams: [
    {
      id: 1,
      title: "Login fix",
      summary: "Planned and fixed the login redirect.",
      minutes: 72,
      hours: [
        {
          hour: "2026-10-04T13",
          minutes: 30,
          note: "Planned the fix",
          periods: null,
          locatedMinutes: 0,
        },
        {
          hour: "2026-10-04T14",
          minutes: 42,
          note: "Fixed the redirect",
          periods: [
            { startedAt: "2026-10-04T17:00:00.000000Z", endedAt: "2026-10-04T17:42:00.000000Z" },
          ],
          locatedMinutes: 42,
        },
      ],
    },
  ],
  hourReports: [
    {
      hour: "2026-10-04T14",
      startedAt: "2026-10-04T17:00:00.000000Z",
      endedAt: "2026-10-04T18:00:00.000000Z",
      activeMinutes: 42,
      summary: "Fixed the login redirect and reviewed a pull request.",
      activities: [
        { description: "Fixed the login redirect for KAN-123", minutes: 21, periods: null },
        { description: "Reviewed the pagination pull request", minutes: 21, periods: null },
      ],
      provider: "cli:claude",
      generatedAt: "2026-10-04T18:01:00.000000Z",
    },
  ],
  panels: {
    focusedMs: 72 * 60_000,
    idleMs: 0,
    awayMs: 4 * 3600_000,
    categories: [{ category: "coding", durationMs: 72 * 60_000 }],
    topApps: [{ appName: "Zed", bundleId: "dev.zed.Zed", durationMs: 42 * 60_000 }],
    hours: Array.from({ length: 24 }, (_, hour) => ({
      hour: `${DAY}T${String(hour).padStart(2, "0")}`,
      focusedMs: hour === 13 ? 30 * 60_000 : hour === 14 ? 42 * 60_000 : 0,
    })),
    workstreams: [{ id: 1, title: "Login fix", minutes: 72 }],
    meetingCount: 1,
    meetingMs: 30 * 60_000,
    codingAgentBlocks: 2,
    codingAgentActiveSeconds: 25 * 60,
  },
};

const emptyTimeline: ActivityTimelineDto = {
  availability: "ready",
  message: null,
  captureEnabled: true,
  sessions: [],
  gaps: [],
  stats: { focusedMs: 0, idleMs: 0, awayMs: 0, topApps: [], categories: [] },
};

const writeText = vi.fn(async () => undefined);

describe("Day summary", () => {
  beforeEach(() => {
    applyInterfaceLocale("en");
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "day_intelligence_day") return readyDay;
      if (command === "activity_timeline") return emptyTimeline;
      if (command === "coding_agents_blocks") return [];
      return undefined;
    });
  });

  afterEach(() => {
    cleanup();
    applyInterfaceLocale("en");
    vi.clearAllMocks();
  });

  it("shows the summary, standup, panels from the data, workstreams, and hour reports", async () => {
    render(<DaySummaryPanel day={DAY} />);

    expect(await screen.findByText("A day focused on the login fix")).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("day_intelligence_day", { request: { day: DAY } });
    expect(screen.getByText(/joined the Weekly sync meeting/)).toBeInTheDocument();
    expect(screen.getByText("Fixed the login redirect (KAN-123)")).toBeInTheDocument();
    expect(screen.getByText(/Generated at .* by claude/)).toBeInTheDocument();

    const focused = document.querySelector('[data-panel="focused"]') as HTMLElement;
    expect(within(focused).getByText("1h 12m")).toBeInTheDocument();
    const meetings = document.querySelector('[data-panel="meetings"]') as HTMLElement;
    expect(within(meetings).getByText("30m")).toBeInTheDocument();
    expect(within(meetings).getByText("1 meeting")).toBeInTheDocument();
    const agents = document.querySelector('[data-panel="codingAgents"]') as HTMLElement;
    expect(within(agents).getByText("2 sessions")).toBeInTheDocument();

    const report = document.querySelector('[data-hour="2026-10-04T14"]') as HTMLElement;
    expect(within(report).getByText("42m")).toBeInTheDocument();
    expect(within(report).getAllByText("21m")).toHaveLength(2);
    expect(screen.getByText("13:00 · 30m")).toBeInTheDocument();
  });

  it("copies the standup as bullet lists in one click", async () => {
    render(<DaySummaryPanel day={DAY} />);
    fireEvent.click(await screen.findByRole("button", { name: "Copy standup" }));

    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    expect(writeText).toHaveBeenCalledWith(
      [
        "Done:",
        "- Fixed the login redirect (KAN-123)",
        "- Reviewed the pagination PR",
        "",
        "In progress:",
        "- Release notes",
        "",
        "Blockers:",
        "- None",
      ].join("\n"),
    );
    expect(await screen.findByRole("button", { name: "Standup copied" })).toBeInTheDocument();
  });

  it("says plainly that it is off without an activity provider", async () => {
    invokeMock.mockImplementation(async () => ({
      ...readyDay,
      provider: "missing",
      summary: null,
      workstreams: [],
      hourReports: [],
    }));
    const onNavigateToSettings = vi.fn();
    render(<DaySummaryPanel day={DAY} onNavigateToSettings={onNavigateToSettings} />);

    expect(await screen.findByText("Day summaries need an activity provider")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Generate summary" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Choose a provider" }));
    expect(onNavigateToSettings).toHaveBeenCalledWith("models");
  });

  it("generates on demand and shows the new summary", async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "day_intelligence_day") return { ...readyDay, summary: null };
      if (command === "day_intelligence_generate") return readyDay;
      return undefined;
    });
    render(<DaySummaryPanel day={DAY} />);

    expect(await screen.findByText(/It is generated at 18:00/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Generate summary" }));
    expect(await screen.findByText("A day focused on the login fix")).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("day_intelligence_generate", {
      request: { day: DAY },
    });
  });

  it("shows a generation failure", async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "day_intelligence_day") return { ...readyDay, summary: null };
      throw { code: "llm_timeout", message: "The provider did not answer in time." };
    });
    render(<DaySummaryPanel day={DAY} />);
    fireEvent.click(await screen.findByRole("button", { name: "Generate summary" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Could not generate the summary: The provider did not answer in time.",
    );
  });

  it("says in the interface language that the day is not ready when the backend refuses", async () => {
    applyInterfaceLocale("pt-BR");
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "day_intelligence_day") return { ...readyDay, summary: null };
      throw {
        code: "day_summary_incomplete",
        message: "The summary was not written because part of the day is not ready.",
      };
    });
    render(<DaySummaryPanel day={DAY} />);
    fireEvent.click(await screen.findByRole("button", { name: "Gerar resumo" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Parte deste dia ainda está sendo processada, então o resumo não foi escrito.",
    );
  });

  it("shows a failed first read with a retry instead of loading forever", async () => {
    let fail = true;
    invokeMock.mockImplementation(async (command: string) => {
      if (command !== "day_intelligence_day") return undefined;
      if (fail) throw { code: "activity_database_closed", message: "The database is closed." };
      return readyDay;
    });
    render(<DaySummaryPanel day={DAY} />);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Could not load the day summary: The database is closed.",
    );
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("A day focused on the login fix")).toBeInTheDocument();
  });

  it("keeps the selected day when the previous day's read answers last", async () => {
    let answerPrevious: (value: DayIntelligenceDto) => void = () => {};
    invokeMock.mockImplementation(async (command: string, args?: { request: { day: string } }) => {
      if (command !== "day_intelligence_day") return undefined;
      if (args?.request.day === "2026-10-03") {
        return new Promise<DayIntelligenceDto>((resolve) => {
          answerPrevious = resolve;
        });
      }
      return readyDay;
    });
    const { rerender } = render(<DaySummaryPanel day="2026-10-03" />);
    rerender(<DaySummaryPanel day={DAY} />);
    expect(await screen.findByText("A day focused on the login fix")).toBeInTheDocument();

    await act(async () =>
      answerPrevious({
        ...readyDay,
        day: "2026-10-03",
        summary: {
          ...(readyDay.summary as NonNullable<DayIntelligenceDto["summary"]>),
          day: "2026-10-03",
          headline: "The previous day",
        },
      }),
    );
    expect(screen.queryByText("The previous day")).not.toBeInTheDocument();
    expect(screen.getByText("A day focused on the login fix")).toBeInTheDocument();
  });

  it("reads in Portuguese and copies the standup with Portuguese headings", async () => {
    applyInterfaceLocale("pt-BR");
    render(<DaySummaryPanel day={DAY} />);

    expect(await screen.findByRole("heading", { name: "Resumo do dia" })).toBeInTheDocument();
    expect(screen.getByText("Em andamento")).toBeInTheDocument();
    expect(screen.getByText("Frentes de trabalho")).toBeInTheDocument();
    const report = document.querySelector('[data-hour="2026-10-04T14"]') as HTMLElement;
    expect(within(report).getByText("42 min")).toBeInTheDocument();
    expect(within(report).getAllByText("21 min")).toHaveLength(2);
    expect(screen.getByText("13:00 · 30 min")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Copiar standup" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    const copied = (writeText.mock.calls[0] as unknown as [string])[0];
    expect(copied).toContain("Feito:\n- Fixed the login redirect (KAN-123)");
    expect(copied).toContain("Bloqueios:\n- Nenhum");
  });

  it("opens the summary of the day a notification asked for", async () => {
    requestTodayOpen("2026-10-03");
    render(<ActivityTimelineView />);

    expect(await screen.findByRole("tab", { name: "Day summary" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("day_intelligence_day", {
        request: { day: "2026-10-03" },
      }),
    );

    // A later click while the view is open switches to that day's summary.
    fireEvent.click(screen.getByRole("tab", { name: "Timeline" }));
    act(() => requestTodayOpen("2026-10-02"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("day_intelligence_day", {
        request: { day: "2026-10-02" },
      }),
    );
    expect(screen.getByRole("tab", { name: "Day summary" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it.each(["en", "pt-BR"] as const)("shows '< 1 min' for 40s in %s", async (locale) => {
    applyInterfaceLocale(locale);
    const dayWithShortActivity: DayIntelligenceDto = {
      ...readyDay,
      day: DAY,
      workstreams: [
        {
          id: 1,
          title: "Frente rápida",
          summary: "Ajuste rápido",
          minutes: 0,
          seconds: 40,
          hours: [
            {
              hour: "2026-10-04T15",
              minutes: 0,
              seconds: 40,
              note: "40s de trabalho",
              periods: null,
              locatedMinutes: 0,
              locatedSeconds: 0,
            },
          ],
        },
      ],
      hourReports: [
        {
          hour: "2026-10-04T15",
          startedAt: "2026-10-04T18:00:00.000000Z",
          endedAt: "2026-10-04T19:00:00.000000Z",
          activeMinutes: 1,
          summary: "Ajuste rápido em segundos.",
          activities: [
            {
              description: "Ajuste de 40 segundos",
              minutes: 0,
              seconds: 40,
              periods: null,
            },
          ],
          provider: "cli:claude",
          generatedAt: "2026-10-04T19:01:00.000000Z",
        },
      ],
    };
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "day_intelligence_day") return dayWithShortActivity;
      if (command === "activity_timeline") return emptyTimeline;
      if (command === "coding_agents_blocks") return [];
      return undefined;
    });

    render(<DaySummaryPanel day={DAY} />);

    const report = (await screen.findByText("Ajuste rápido em segundos.")).closest(
      ".day-hour-report",
    ) as HTMLElement;
    expect(report).toBeInTheDocument();

    // The activity with 40s displays "< 1 min" and NEVER "0 min"
    const activityMinutes = report.querySelector(".day-hour-activity-minutes") as HTMLElement;
    expect(activityMinutes).toHaveTextContent("< 1 min");
    expect(report).not.toHaveTextContent("0 min");

    // Both the workstream duration and its hour display "< 1 min", never "0 min"
    const ws = screen.getByText("Frente rápida").closest(".day-workstream") as HTMLElement;
    const wsMinutes = ws.querySelector(".day-workstream-minutes") as HTMLElement;
    const wsHour = ws.querySelector(".day-workstream-hour") as HTMLElement;
    expect(wsMinutes).toHaveTextContent("< 1 min");
    expect(wsHour).toHaveTextContent("< 1 min");
    expect(ws).not.toHaveTextContent("0 min");
  });
});

describe("Day summary settings", () => {
  afterEach(() => {
    cleanup();
    applyInterfaceLocale("en");
  });

  it("saves the summary time, the notification switch, and quiet hours", () => {
    const onSave = vi.fn();
    const settings = {
      ...DEFAULT_ACTIVITY_SETTINGS,
      notifications: {
        enabled: true,
        quietHours: { enabled: true, start: "22:00", end: "08:00" },
      },
    };
    render(<DaySummarySettingsSection settings={settings} saving={false} onSave={onSave} />);

    fireEvent.change(screen.getByLabelText("Summary time"), { target: { value: "17:30" } });
    expect(onSave).toHaveBeenLastCalledWith({ ...settings, daySummary: { time: "17:30" } });

    fireEvent.change(screen.getByLabelText("Quiet until"), { target: { value: "07:00" } });
    expect(onSave).toHaveBeenLastCalledWith({
      ...settings,
      notifications: {
        enabled: true,
        quietHours: { enabled: true, start: "22:00", end: "07:00" },
      },
    });

    fireEvent.click(screen.getByRole("switch", { name: "Notifications" }));
    expect(onSave).toHaveBeenLastCalledWith({
      ...settings,
      notifications: { ...settings.notifications, enabled: false },
    });
  });
});

describe("Measured activity in Today", () => {
  const coverage = {
    basic: 0.6,
    content: 0.4,
    eligibleMs: 6000000,
    combined: 0.7,
    importedOnlyMs: 600000,
    expiredMs: 0,
    failureMs: 600000,
    unknownMs: 1800000,
    recordedDays: 1,
    partialDays: 1,
  };
  const measurement = {
    version: 2,
    stale: true,
    revision: 3,
    foregroundMs: 1560000,
    interactionMs: 1500000,
    observedMs: 1500000,
    estimableMs: 0,
    unassignedMs: 60000,
    coverage,
  };
  const startMs = Date.parse("2026-10-04T12:00Z"),
    endMs = startMs + 1560000;
  const current = { measurement, startMs, endMs, focusMs: 1500000 };
  const sample = {
    reference: "abc",
    sessionId: 15,
    startMs,
    endMs,
    objective: "Atlas",
    origin: "rule",
    decision: "pending",
    corrected: false,
    revision: 3,
  };
  const trends = {
    available: true,
    tags: ["Dev"],
    goals: [],
    focusMs: 1500000,
    longestMs: 1500000,
    interruptions: 1,
    interruptionMs: 60000,
    returns: 1,
    appSwitches: 2,
    objectiveSwitches: 0,
    hours: [
      {
        startMs: startMs - 3600000,
        endMs: startMs,
        coveredMs: 0,
        focusMs: 0,
        returns: 0,
        appSwitches: 0,
        objectiveSwitches: 0,
        interruptions: 0,
      },
      {
        coveredMs: endMs - startMs,
        startMs,
        endMs,
        focusMs: 1500000,
        returns: 1,
        appSwitches: 2,
        objectiveSwitches: 0,
        interruptions: 1,
      },
    ],
    blocks: [
      {
        startMs,
        endMs,
        objective: "Atlas",
        origins: ["rule"],
        durationMs: 1500000,
        interruptionMs: 60000,
      },
    ],
  };
  const report = {
    measurement: { ...measurement, stale: false },
    trends,
    comparison: {
      unequal: true,
      current,
      previous: {
        ...current,
        measurement: { ...measurement, coverage: { ...coverage, basic: 0.2 } },
      },
    },
    projects: [
      {
        name: "Atlas",
        humanMs: 1500000,
        executionMs: null,
        waitingMs: null,
        origins: ["rule"],
        sources: [],
        failed: 0,
        attempts: 0,
        completed: 0,
        delivered: 0,
        reopened: 0,
        blocked: 0,
        interventions: 0,
      },
    ],
    unavailable: ["zeron"],
    calibration: {
      correct: 16,
      evaluated: 20,
      pending: 5,
      abstained: 0,
      corrected: 1,
      unclassified: 1,
      paired: 20,
      pairedCorrect: 16,
      previousCorrect: 15,
      samples: [sample],
    },
  };
  beforeEach(() => {
    applyInterfaceLocale("en");
    invokeMock.mockImplementation(async (cmd, { request } = {}) => {
      if (cmd === "day_intelligence_day")
        return {
          ...readyDay,
          provider: "missing",
          summary: null,
          panels: { ...readyDay.panels, measurement },
        };
      if (cmd !== "day_activity_report") return;
      if (request.calendar)
        return request.calendar.source === "disconnect"
          ? { state: "disconnected", events: [], accounts: [] }
          : {
              state: "ready",
              events: [
                {
                  startMs,
                  endMs,
                  reference: "calendar",
                  title: "Design",
                  partial: true,
                  observedMs: 0,
                  meetingMs: 0,
                  confirmed: false,
                  conflict: true,
                },
              ],
              plannedMs: 1560000,
              observedMs: 0,
              accounts: [],
            };
      if (request.update?.action === "save")
        return {
          ...report,
          trends: { ...trends, goals: [{ ...request.update.goal, actualMs: 1500000, met: true }] },
        };
      if (request.update?.action === "review")
        return {
          ...report,
          calibration: {
            ...report.calibration,
            abstained: 1,
            pending: 4,
            samples: [{ ...sample, decision: "abstained" }],
          },
        };
      return report;
    });
  });
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
    applyInterfaceLocale("en");
  });
  const open = async (name: string) => {
    render(<DaySummaryPanel day={DAY} />);
    fireEvent.click(await screen.findByRole("button", { name }));
  };
  it("keeps goals editable without a provider and separates switches from interruptions", async () => {
    await open("Focus and goals");
    expect(await screen.findByText(/2 app switches/)).toBeInTheDocument();
    expect(screen.getByText(/Totals are current/)).toBeInTheDocument();
    expect(screen.getByText(/1m excluded/)).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Tag"), { target: { value: "Dev" } });
    fireEvent.change(screen.getByLabelText("Role"), { target: { value: "focus" } });
    fireEvent.change(screen.getByLabelText("Daily minimum (min)"), { target: { value: "25" } });
    fireEvent.change(screen.getByLabelText("Daily maximum (min)"), { target: { value: "55" } });
    fireEvent.click(screen.getByRole("button", { name: "Save goal" }));
    expect(await screen.findByText("Goal met")).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("day_activity_report", {
      request: expect.objectContaining({
        day: DAY,
        update: { action: "save", goal: { tag: "Dev", role: "focus", minimum: 25, maximum: 55 } },
      }),
    });
  });
  it("compares four periods with explicit unequal coverage", async () => {
    await open("Compare periods");
    for (const period of ["week", "month", "year", "day"]) {
      fireEvent.change(await screen.findByLabelText("Period"), { target: { value: period } });
      await waitFor(() =>
        expect(invokeMock).toHaveBeenCalledWith("day_activity_report", {
          request: expect.objectContaining({ day: DAY, period }),
        }),
      );
    }
    expect(screen.getByText(/Coverage differs/)).toBeInTheDocument();
    expect(screen.getByText(/20% basic/)).toBeInTheDocument();
    expect(screen.getAllByText(/10m from Trace · 70% combined/).length).toBeGreaterThan(0);
  });
  it("does not infer attendance and clears the calendar", async () => {
    await open("Calendar");
    fireEvent.click(await screen.findByRole("button", { name: "Use system calendar" }));
    expect(await screen.findByText("Design")).toBeInTheDocument();
    expect(screen.getByText(/Planned only/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Disconnect calendar" }));
    await waitFor(() => expect(screen.queryByText("Design")).toBeNull());
    expect(screen.getByText(/Calendar disconnected/)).toBeInTheDocument();
  });
  it("keeps pending and explicit abstention outside the paired sample", async () => {
    await open("Review sample");
    expect(await screen.findByText(/16 of 20 correct/)).toBeInTheDocument();
    expect(screen.getByText(/5 pending/)).toBeInTheDocument();
    expect(screen.getByText(/15 of 20 previously/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Abstain" }));
    expect(await screen.findByText(/4 pending/)).toHaveTextContent("1 abstained");
    expect(screen.getByText(/16 of 20 correct/)).toBeInTheDocument();
  });
  it("retention stage5 separates a completion from a later reopening in project history", async () => {
    await open("Projects");
    const select = await screen.findByLabelText("Period");
    const fact = {
      kind: "completed",
      reference: "event-1",
      startMs,
      endMs,
      certainty: "observed",
      originExpired: false,
    };
    invokeMock.mockResolvedValueOnce({
      ...report,
      history: [
        {
          project: "local-digest",
          name: null,
          humanMs: 0,
          executionMs: 120000,
          delivery: "unavailable",
          facts: [
            fact,
            {
              ...fact,
              reference: "event-2",
              kind: "reopened",
              startMs: startMs + 86400000,
              endMs: endMs + 86400000,
              originExpired: true,
            },
          ],
        },
      ],
    });
    fireEvent.change(select, { target: { value: "week" } });
    const history = await screen.findByRole("region", { name: "Project history" });
    expect(history).toHaveTextContent(/Execution completed.*Reopened/);
    expect(history).toHaveTextContent("Source expired");
    expect(history).toHaveTextContent("Delivery unavailable");
    expect(history).not.toHaveTextContent("local-digest");
  });
  it("shows project time and leaves unsupported execution unavailable", async () => {
    await open("Projects");
    expect(await screen.findByText(/Human interaction/)).toBeInTheDocument();
    expect(screen.getByText(/Execution unavailable/)).toBeInTheDocument();
    expect(screen.queryByText(/hours saved|ranking/i)).toBeNull();
  });
  it("explains which reports remain local without a provider", async () => {
    await open("Focus and goals");
    expect(
      await screen.findByText(/Goals, time totals and sample reviews work offline/),
    ).toBeInTheDocument();
  });
  it.each([
    ["revoked", "Calendar access was revoked."],
    ["denied", "Calendar access is not authorized."],
    ["unavailable", "Calendar unavailable on this device."],
  ])("clears a previous title on %s", async (state, text) => {
    await open("Calendar");
    const button = await screen.findByRole("button", { name: "Use system calendar" });
    fireEvent.click(button);
    expect(await screen.findByText("Design")).toBeInTheDocument();
    invokeMock.mockResolvedValueOnce({ state, events: [], accounts: [] });
    fireEvent.click(button);
    expect(await screen.findByText((s) => s.includes(text))).toBeInTheDocument();
    expect(screen.queryByText("Design")).toBeNull();
  });
  it("reports failures, attempts and the validation denominator separately", async () => {
    await open("Compare periods");
    const select = await screen.findByLabelText("Period");
    invokeMock.mockResolvedValueOnce({
      ...report,
      projects: [
        {
          ...report.projects[0],
          sources: ["zeron"],
          executionMs: 120000,
          waitingMs: 60000,
          attempts: 3,
          failed: 1,
          completed: 2,
          delivered: 1,
          interventions: 1,
          blocked: 1,
          reopened: 1,
        },
      ],
    });
    fireEvent.change(select, { target: { value: "week" } });
    await waitFor(() => expect(select).toHaveValue("week"));
    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    expect(await screen.findByText(/Attempts 3 · Failures 1/)).toBeInTheDocument();
    expect(screen.getByText(/Confirmed deliveries 1 of 2 completed items/)).toBeInTheDocument();
  });
  it("allows retry after losing access during a comparison", async () => {
    await open("Compare periods");
    const select = await screen.findByLabelText("Period");
    invokeMock.mockRejectedValueOnce(new Error("unavailable"));
    fireEvent.change(select, { target: { value: "year" } });
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not read the report");
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByLabelText("Period")).toBeInTheDocument();
  });
  it("does not report zero focus for an hour without coverage", async () => {
    await open("Focus and goals");
    const toggle = await screen.findByText("Estimated focus by hour");
    fireEvent.click(toggle);
    expect(await screen.findByText("No recorded coverage")).toBeInTheDocument();
    expect(screen.getAllByRole("meter")).toHaveLength(1);
  });
});
