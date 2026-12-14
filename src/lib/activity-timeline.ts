import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const ACTIVITY_TIMELINE_EVENT = "clovy://activity-timeline";

export type ActivityTimelineAvailability =
  | "ready"
  | "neverEnabled"
  | "unsupported"
  | "keyMissing"
  | "error";

export type ActivityCategory =
  | "coding"
  | "codeReview"
  | "meeting"
  | "communication"
  | "design"
  | "documentation"
  | "planning"
  | "deploymentDevops"
  | "research"
  | "idlePersonal"
  | "unknown";

export type TimelineSessionDto = {
  id: number;
  appName: string;
  bundleId: string | null;
  contextKind: "domain" | "workspace" | null;
  context: string | null;
  startedAt: string;
  endedAt: string;
  durationMs: number;
  active: boolean;
  category: ActivityCategory;
  confidence: number;
  windowTitle: string | null;
};

export type TimelineGapKind =
  | "idle"
  | "sleep"
  | "paused"
  | "unknown"
  | "locked"
  | "permissions"
  | "error"
  | "excluded"
  | "off";
export type TimelinePauseReason = "manual" | "workHours" | "lowDisk" | "protectedVideo";

export type TimelineGapDto = {
  id: number;
  startedAt: string;
  endedAt: string;
  durationMs: number;
  kind: TimelineGapKind;
  pauseReason: TimelinePauseReason | null;
  /** Still going on: runs to the time of the read (`id` is 0). */
  ongoing: boolean;
};

export type TimelineStatsDto = {
  focusedMs: number;
  idleMs: number;
  awayMs: number;
  /** Apps told apart by bundle id; the name groups only sessions without one. */
  topApps: { appName: string; bundleId: string | null; durationMs: number }[];
  categories: { category: ActivityCategory; durationMs: number }[];
};

export type ActivityPeriod = "day" | "week" | "month";
export type ParallelInterval = {
  startMs: number;
  endMs: number;
  appName: string;
  signal: "visibility" | "output" | "microphone" | "meeting" | "agent";
  state: "active" | "inactive" | "visible" | "hidden" | "unavailable";
};
export type ActivityReport = TimelineStatsDto & {
  originExpired?: boolean;
  objectives?: Objectives | null;
  version: number;
  revision: number;
  foregroundMs: number;
  interactionMs: number;
  estimatedFocusMs: number;
  readingMs: number;
  supervisionMs: number;
  meetingMs: number;
  agentMs: number | null;
  unclassifiedMs: number;
  parallel: ParallelInterval[];
  documents: Record<number, string>;
  coverage: {
    fromMs: number;
    toMs: number;
    eligibleMs: number;
    excludedMs: number;
    pausedMs: number;
    failureMs: number;
    unknownMs: number;
    expiredMs: number;
    basicMs: number;
    contextualMs: number;
    contentMs: number;
    importedMs: number;
    importedOnlyMs: number;
    basic: number | null;
    contextual: number | null;
    content: number | null;
    combined: number | null;
    reason: "noEligibleTime" | "expired" | null;
    recordedDays: number;
    partialDays: number;
  };
};

export type ActivityTimelineDto = {
  report?: ActivityReport | null;
  availability: ActivityTimelineAvailability;
  message: string | null;
  captureEnabled: boolean;
  sessions: TimelineSessionDto[];
  gaps: TimelineGapDto[];
  stats: TimelineStatsDto;
};

export type TimelineSessionDetailDto = {
  session: TimelineSessionDto;
  windows: {
    windowTitle: string | null;
    browserUrl: string | null;
    firstSeenAt: string;
    lastSeenAt: string;
    frameCount: number;
  }[];
  textExcerpt: string | null;
};

export type TimelineSearchResultDto = {
  sessionId: number;
  appName: string;
  windowTitle: string | null;
  browserUrl: string | null;
  seenAt: string;
  snippet: string;
};

export type ActivityTimelineSearchDto = {
  availability: ActivityTimelineAvailability;
  results: TimelineSearchResultDto[];
};

export async function activityTimeline(request: {
  from: string;
  to: string;
}): Promise<ActivityTimelineDto> {
  return invoke<ActivityTimelineDto>("activity_timeline", { request });
}

export async function activityTimelineSession(id: number): Promise<TimelineSessionDetailDto> {
  return invoke<TimelineSessionDetailDto>("activity_timeline_session", { request: { id } });
}

export async function activityTimelineSearch(request: {
  query: string;
  from?: string | null;
  to?: string | null;
  limit?: number | null;
}): Promise<ActivityTimelineSearchDto> {
  return invoke<ActivityTimelineSearchDto>("activity_timeline_search", {
    request: {
      query: request.query,
      from: request.from ?? null,
      to: request.to ?? null,
      limit: request.limit ?? null,
    },
  });
}

export async function onActivityTimelineUpdated(
  callback: (privacy: boolean) => void,
): Promise<UnlistenFn> {
  return listen<{ privacy?: boolean }>(ACTIVITY_TIMELINE_EVENT, (event) => {
    callback(event?.payload?.privacy === true);
  });
}

// One lookup per bundle id per session: icons do not change while Clovy runs.
const appIcons = new Map<string, Promise<string | null>>();

/**
 * The installed app's real icon (PNG data URL) resolved on this Mac by bundle
 * id, or null when the app is gone or its icon cannot be read.
 */
export function activityAppIcon(bundleId: string): Promise<string | null> {
  let icon = appIcons.get(bundleId);
  if (!icon) {
    icon = invoke<string | null>("activity_app_icon", { request: { bundleId } }).catch(() => null);
    appIcons.set(bundleId, icon);
  }
  return icon;
}

/**
 * Computes local day bounds (midnight to next local midnight) as ISO strings.
 * DST-safe via local Date constructor.
 */
export function dayRange(date: Date, period: ActivityPeriod = "day"): { from: string; to: string } {
  const start = new Date(date.getFullYear(), date.getMonth(), date.getDate(), 0, 0, 0, 0);
  if (period === "week") start.setDate(start.getDate() - ((start.getDay() + 6) % 7));
  if (period === "month") start.setDate(1);
  const end =
    period === "month"
      ? new Date(start.getFullYear(), start.getMonth() + 1, 1)
      : new Date(
          start.getFullYear(),
          start.getMonth(),
          start.getDate() + (period === "week" ? 7 : 1),
        );
  return {
    from: start.toISOString(),
    to: end.toISOString(),
  };
}

export type Attribution = {
  objective: string | null;
  tags: string[];
  origin: "correction" | "intent" | "rule" | "link" | "root" | "local" | "suggestion" | "unknown";
  confidence: "verified" | "estimated" | "unknown";
  pending: boolean;
  references: string[];
};
export type ObjectivePiece = {
  interruption?: boolean;
  sessionId: number;
  startMs: number;
  endMs: number;
  attribution: Attribution;
};
export type Objectives = {
  version: number;
  revision: number;
  pieces: ObjectivePiece[];
  blocks: {
    objective: string;
    startMs: number;
    endMs: number;
    durationMs: number;
    interruptionMs: number;
    estimated: boolean;
  }[];
  appSwitches: number;
  objectiveSwitches: number;
  attributedMs: number;
  stale: boolean;
  canUndo: boolean;
  unavailable: ("zeron" | "aside" | "github" | "linear" | "telegram" | "codingAgent")[];
  roots: { id: number; name: string }[];
  intent?: {
    label: string;
    startedAt: number;
    deadline: number | null;
    endedAt: number | null;
    reminder: boolean;
    reason: "manual" | "scheduled" | "absence" | "sleep" | null;
  } | null;
};
export type ActivityEdit = {
  kind: "correction" | "split" | "merge" | "rule";
  fromMs: number;
  toMs: number;
  splitMs?: number;
  objective: string;
  tags: string[];
  field: "app" | "title" | "path" | "url";
  pattern: string;
  priority: number;
  future: boolean;
};
export type EditPreview = {
  token: string;
  records: number[];
  changed: number[];
  conflicts: number[];
  deltaMs: number;
  fromMs: number;
  toMs: number;
};
export type ActivityChange =
  | { action: "erase"; fromMs: number; toMs: number }
  | { action: "preview" | "apply"; edit: ActivityEdit; token?: string }
  | { action: "undo" | "end" | "recover" | "allowFolder" }
  | { action: "forgetFolder"; folderId: number }
  | {
      action: "start";
      label: string;
      minutes?: number;
      absentMinutes?: number;
      sleepMinutes?: number;
    };

export function editActivity(revision: number, change: ActivityChange) {
  return invoke<EditPreview | null>("activity_edit", { request: { revision, ...change } });
}
