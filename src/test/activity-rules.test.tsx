import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ActivityTimelineView } from "../components/activity-timeline/ActivityTimelineView";
import { applyInterfaceLocale } from "../i18n/locale";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}), emit: vi.fn() }));
const start = new Date().setHours(0, 0, 0, 0);
const sessions = [1, 2, 3].map((id) => ({
  id,
  appName: "Zeron",
  bundleId: null,
  contextKind: null,
  context: null,
  category: id === 3 ? "codeReview" : "unknown",
  confidence: 0,
  active: false,
  windowTitle: "Demo",
  startedAt: new Date(start + (id - 1) * 60000).toISOString(),
  endedAt: new Date(start + id * 60000).toISOString(),
  durationMs: 60000,
}));
const stats = { focusedMs: 180000, idleMs: 0, awayMs: 0, topApps: [], categories: [] };
const requests = () =>
  invoke.mock.calls.filter(([name]) => name === "activity_edit").map(([, a]) => a.request);
beforeEach(() => {
  applyInterfaceLocale("en");
  invoke.mockReset();
  let revision = 1;
  invoke.mockImplementation(async (cmd, { request } = {}) => {
    if (cmd === "coding_agents_blocks") return [];
    if (cmd === "activity_timeline_session")
      return { session: sessions[request.id - 1], windows: [], textExcerpt: null };
    if (cmd === "activity_edit") {
      if (request.action === "preview")
        return {
          token: "r1",
          records: [1, 2, 3],
          conflicts: [2],
          changed: [1, 3],
          deltaMs: 120000,
          fromMs: start,
          toMs: start + 180000,
        };
      revision++;
      return null;
    }
    if (cmd === "activity_timeline") {
      const pieces = sessions.map((s) => ({
        sessionId: s.id,
        startMs: Date.parse(s.startedAt),
        endMs: Date.parse(s.endedAt),
        attribution: {
          objective:
            s.id === 2 ? "Manual" : revision === 2 ? "Launch" : s.id === 3 ? "code_review" : null,
          origin:
            s.id === 2 ? "correction" : revision === 2 ? "rule" : s.id === 3 ? "local" : "unknown",
          confidence:
            s.id === 2 || revision === 2 ? "verified" : s.id === 3 ? "estimated" : "unknown",
          tags: s.id === 2 ? ["Manual"] : revision === 2 ? ["Work", "Demo"] : [],
          references: [],
        },
      }));
      return {
        availability: "ready",
        captureEnabled: true,
        sessions,
        gaps: [],
        stats,
        report: {
          ...stats,
          version: 2,
          revision: 1,
          parallel: [],
          foregroundMs: 180000,
          interactionMs: 0,
          estimatedFocusMs: 0,
          readingMs: 0,
          supervisionMs: 0,
          agentMs: null,
          meetingMs: 0,
          unclassifiedMs: 180000,
          documents: {},
          coverage: {
            fromMs: start,
            toMs: start + 180000,
            eligibleMs: 180000,
            basicMs: 180000,
            contextualMs: 0,
            contentMs: 0,
            recordedDays: 1,
            partialDays: 0,
          },
          objectives: {
            revision,
            pieces,
            blocks: [],
            appSwitches: 0,
            objectiveSwitches: 0,
            unavailable: ["zeron", "aside", "telegram"],
            roots: [],
            canUndo: true,
            stale: revision > 1,
          },
        },
      };
    }
    return null;
  });
});
afterEach(() => {
  cleanup();
  applyInterfaceLocale("en");
});
async function detail() {
  const user = userEvent.setup();
  render(<ActivityTimelineView />);
  await user.click(await screen.findByRole("button", { name: "Sessions" }));
  const first = (await screen.findAllByRole("button", { name: /Zeron/ }))[0];
  first.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("button", { name: "Edit attribution" }));
  return user;
}
it("previews three records, protects the manual correction, saves one total with two tags and undoes by keyboard", async () => {
  const user = await detail();
  await user.selectOptions(screen.getByLabelText("Action"), "rule");
  await user.type(screen.getByLabelText("Objective"), "Launch");
  await user.type(screen.getByLabelText("Tags"), "Work, Demo, Work");
  await user.click(screen.getByRole("button", { name: "Preview" }));
  expect(await screen.findByText(/3 records.*2 changes.*1 conflict/)).toBeTruthy();
  expect(requests()).toHaveLength(1);
  expect(requests()[0].edit).toMatchObject({
    kind: "rule",
    pattern: "Zeron",
    field: "app",
    tags: ["Work", "Demo"],
    future: false,
  });
  const save = screen.getByRole("button", { name: "Save changes" });
  save.focus();
  await user.keyboard("{Enter}");
  expect(await screen.findByText(/Launch.*Work.*Demo/)).toBeTruthy();
  expect(requests()[1]).toMatchObject({
    action: "apply",
    token: "r1",
    revision: 1,
    edit: requests()[0].edit,
  });
  const undo = screen.getByRole("button", { name: "Undo change" });
  undo.focus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(requests()[2]).toMatchObject({ action: "undo", revision: 2 }));
  await waitFor(() => expect(screen.queryByText(/Launch.*Work.*Demo/)).toBeNull());
});
it("rejects a suggested match without a write and invalidates preview when switching to future only", async () => {
  const user = await detail();
  await user.selectOptions(screen.getByLabelText("Action"), "rule");
  await user.click(screen.getByRole("button", { name: "Dismiss suggestion" }));
  expect(requests()).toEqual([]);
  expect((screen.getByLabelText("Match") as HTMLInputElement).value).toBe("");
  await user.type(screen.getByLabelText("Match"), "Zeron");
  await user.type(screen.getByLabelText("Objective"), "Demo");
  await user.click(screen.getByRole("button", { name: "Preview" }));
  await screen.findByRole("button", { name: "Save changes" });
  await user.click(screen.getByLabelText("Future only"));
  expect(screen.queryByRole("button", { name: "Save changes" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Preview" }));
  expect(requests().map((r) => [r.action, r.edit.future])).toEqual([
    ["preview", false],
    ["preview", true],
  ]);
});
it("opens the objective list and starts a timed session with optional absence tracking without recorder commands", async () => {
  applyInterfaceLocale("pt-BR");
  const user = userEvent.setup();
  render(<ActivityTimelineView />);
  await user.click(await screen.findByRole("button", { name: "Objetivos" }));
  await user.click(screen.getByRole("button", { name: "Nova sessão" }));
  await user.type(screen.getByLabelText("Etiqueta"), "Teste");
  fireEvent.change(screen.getByLabelText("Duração em minutos"), { target: { value: "35" } });
  await user.click(screen.getByLabelText("Encerrar por ausência"));
  await user.click(screen.getByRole("button", { name: "Iniciar sessão" }));
  expect(requests()[0]).toMatchObject({
    action: "start",
    label: "Teste",
    minutes: 35,
    absentMinutes: 120,
    sleepMinutes: 30,
  });
  expect(invoke.mock.calls.filter(([name]) => /record|meeting/.test(name))).toHaveLength(0);
});

it("keeps exact split and merge bounds and discards a canceled preview", async () => {
  const user = await detail();
  const action = screen.getByLabelText("Action");
  await user.selectOptions(action, "split");
  await user.click(screen.getByRole("button", { name: "Preview" }));
  expect(requests()[0].edit).toMatchObject({
    kind: "split",
    fromMs: start,
    toMs: start + 60000,
    splitMs: start + 30000,
  });
  await user.selectOptions(action, "merge");
  await user.type(screen.getByLabelText("Objective"), "Demo");
  const end = new Date(start + 180000);
  fireEvent.change(screen.getByLabelText("To"), {
    target: {
      value: new Date(end.getTime() - end.getTimezoneOffset() * 60000).toISOString().slice(0, -1),
    },
  });
  await user.click(screen.getByRole("button", { name: "Preview" }));
  expect(requests()[1].edit).toMatchObject({ kind: "merge", fromMs: start, toMs: start + 180000 });
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  expect(requests().map((r) => r.action)).toEqual(["preview", "preview"]);
});
it("keeps invalid and editing URLs out of previews and strips sensitive URL components", async () => {
  const user = await detail();
  await user.selectOptions(screen.getByLabelText("Action"), "rule");
  await user.selectOptions(screen.getByLabelText("Match by"), "url");
  await user.type(screen.getByLabelText("Objective"), "Demo");
  await user.type(
    screen.getByLabelText("Match"),
    "https://example:demo@demo.invalid/review?filter=example#edit",
  );
  await user.click(screen.getByRole("button", { name: "Preview" }));
  expect(requests()[0].edit.pattern).toBe("https://demo.invalid/review");
});

it("localizes estimated categories without rewriting user supplied names", async () => {
  applyInterfaceLocale("pt-BR");
  const user = userEvent.setup();
  render(<ActivityTimelineView />);
  await user.click(await screen.findByRole("button", { name: "Objetivos" }));
  const row = screen.getByRole("button", { name: /Zeron.*Revisão de código/ });
  await user.click(row);
  await screen.findByRole("button", { name: "Corrigir atribuição" });
  expect(screen.queryByText(/code_review/)).toBeNull();
});

it("shows an objective once when its tag has the same name and counts time once", async () => {
  applyInterfaceLocale("pt-BR");
  const user = userEvent.setup();
  render(<ActivityTimelineView />);
  await user.click(await screen.findByRole("button", { name: "Objetivos" }));
  await user.selectOptions(screen.getByLabelText("Etiquetas"), "Manual");
  expect(screen.queryByText(/Manual · Manual/)).toBeNull();
  expect(screen.getByText("Tempo atribuído a objetivos · 1 min")).toBeTruthy();
});

it("retention stage5 deletes only the displayed interval after confirmation", async () => {
  const user = await detail();
  await user.click(screen.getByRole("button", { expanded: true }));
  const button = screen.getByRole("button", { name: "Delete interval" });
  await user.click(button);
  const dialog = await screen.findByRole("dialog");
  expect(dialog).toHaveClass("retention-dialog");
  expect(dialog).toHaveTextContent("cannot be undone");
  await user.keyboard("{Escape}");
  expect(requests()).toEqual([]);
  await user.click(button);
  await user.click(await screen.findByRole("button", { name: "Delete activity" }));
  expect(requests()).toEqual([
    { action: "erase", revision: 1, fromMs: start, toMs: start + 60000 },
  ]);
});
