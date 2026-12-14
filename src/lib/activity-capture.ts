import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { type CodingAgentSourcesDto, DEFAULT_CODING_AGENT_SOURCES } from "./coding-agents";

export const ACTIVITY_STATE_EVENT = "clovy://activity-state";

export type ActivityWorkHoursDto = {
  enabled: boolean;
  days: number[]; // ISO weekday 1=Mon..7=Sun
  start: string; // "HH:MM" 24h local
  end: string; // "HH:MM"
};

/** Activity notifications: the switch and quiet hours ("HH:MM", local). */
export type ActivityNotificationSettingsDto = {
  enabled: boolean;
  quietHours: { enabled: boolean; start: string; end: string };
};

export type CaptureLevel = "basic" | "contextual" | "intelligent";
export type CaptureFields = Record<
  "title" | "url" | "document" | "text" | "ocr" | "clipboard",
  boolean
>;
export const DEFAULT_CAPTURE_FIELDS: CaptureFields = {
  title: true,
  url: true,
  document: false,
  text: true,
  ocr: true,
  clipboard: true,
};

export type ActivitySettingsDto = {
  captureLevel?: CaptureLevel;
  allowContinuity?: boolean;
  captureFields?: CaptureFields;
  enabled: boolean;
  windowVisibility?: boolean;
  audioActivity?: boolean;
  inactivityMinutes?: number;
  secondaryMonitors: boolean;
  inputEvents: boolean;
  pauseOnProtectedVideo: boolean;
  ignoredApps: string[];
  ignoredDomains: string[];
  workHours: ActivityWorkHoursDto;
  retentionDays: number;
  structuredRetention?: RetentionPeriod | null;
  dailyRetention?: RetentionPeriod | null;
  monthlyRetention?: RetentionPeriod | null;
  projectRetention?: RetentionPeriod | null;
  /** When the day summary is generated on its own ("HH:MM", local). */
  daySummary: { time: string };
  notifications: ActivityNotificationSettingsDto;
  codingAgents: CodingAgentSourcesDto;
};

export type ActivityPauseReason = "manual" | "workHours" | "lowDisk" | "protectedVideo";

export type ActivityRequiredPermission = "accessibility" | "screenRecording";

export type ActivityStateDto =
  | { kind: "off" }
  | { kind: "active" }
  | { kind: "locked" }
  | { kind: "paused"; reason: ActivityPauseReason }
  | { kind: "needsPermissions"; missing: ActivityRequiredPermission[] }
  | { kind: "keyMissing" }
  | { kind: "error"; message: string };

export type ActivityPermissionState = "granted" | "denied" | "notDetermined" | "unsupported";

export type ActivityPermissionsDto = {
  accessibility: ActivityPermissionState;
  screenRecording: ActivityPermissionState;
  inputMonitoring: ActivityPermissionState;
};

export type ActivityStatusDto = {
  supported: boolean;
  settings: ActivitySettingsDto;
  state: ActivityStateDto;
  permissions: ActivityPermissionsDto;
  manualPause: boolean;
  lastFrameAt: string | null;
  lastTickAt?: string | null;
  lastStoredAt?: string | null;
  storedUnavailable?: boolean;
  processedThrough?: string | null;
  pauseUntil?: string | null;
  effectiveLevel?: CaptureLevel | null;
  reason?: string;
  coverage?: {
    eligibleMs: number;
    basicMs: number;
    contextualMs: number;
    contentMs: number;
  } | null;
  reducedQuality?: boolean;
  debugExportAvailable: boolean;
};

export type ActivityDebugExportDto = {
  path: string;
  frames: number;
  secondaryFrames: number;
  inputEvents: number;
  pauses: number;
  codingAgentBlocks: number;
};

export const DEFAULT_ACTIVITY_SETTINGS: ActivitySettingsDto = {
  enabled: true,
  windowVisibility: false,
  audioActivity: false,
  inactivityMinutes: 5,
  secondaryMonitors: false,
  inputEvents: true,
  pauseOnProtectedVideo: true,
  ignoredApps: [],
  ignoredDomains: [],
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

export async function activityStatus(): Promise<ActivityStatusDto> {
  return invoke<ActivityStatusDto>("activity_status");
}

export type RetentionPeriod = number | "months12" | "months24" | "untilDeleted";
export function activityRetentionPreview(settings: ActivitySettingsDto) {
  return invoke<{ affected: number; token: string; reduced: boolean }>(
    "activity_retention_preview",
    { request: { settings } },
  );
}
export async function activitySaveSettings(
  settings: ActivitySettingsDto,
  token?: string,
): Promise<ActivityStatusDto> {
  return invoke<ActivityStatusDto>("activity_save_settings", {
    request: token ? { settings, token } : { settings },
  });
}

export async function activitySetPaused(paused: boolean, minutes?: 15): Promise<ActivityStatusDto> {
  return invoke<ActivityStatusDto>("activity_set_paused", {
    request: minutes ? { paused, minutes } : { paused },
  });
}

export async function activityRequestPermission(
  permission: "accessibility" | "screenRecording" | "inputMonitoring",
): Promise<ActivityStatusDto> {
  return invoke<ActivityStatusDto>("activity_request_permission", {
    request: { permission },
  });
}

export async function activityRetryCapture(): Promise<ActivityStatusDto> {
  return invoke<ActivityStatusDto>("activity_retry_capture");
}

export async function activityRecreateDatabase(): Promise<ActivityStatusDto> {
  return invoke<ActivityStatusDto>("activity_recreate_database");
}

export async function activityDebugExport(): Promise<ActivityDebugExportDto> {
  return invoke<ActivityDebugExportDto>("activity_debug_export");
}

export async function onActivityState(
  callback: (status: ActivityStatusDto) => void,
): Promise<UnlistenFn> {
  return listen<ActivityStatusDto>(ACTIVITY_STATE_EVENT, (event) => {
    callback(event.payload);
  });
}

export function normalizeDomain(raw: string): string {
  let s = raw.trim().toLowerCase();
  if (!s) return "";
  if (!/^[a-z0-9+.-]+:\/\//i.test(s)) {
    s = `https://${s}`;
  }
  try {
    const url = new URL(s);
    let host = url.hostname;
    if (host.startsWith("www.")) {
      host = host.slice(4);
    }
    return host;
  } catch {
    s = s.replace(/^[a-z0-9+.-]+:\/\//i, "");
    s = s.split(/[/?#:]/)[0] ?? "";
    if (s.startsWith("www.")) {
      s = s.slice(4);
    }
    return s;
  }
}

export type TraceSelection = {
  csv: string;
  device: string;
  timeZone: string;
  from: string;
  to: string;
};
export type TracePreview = {
  token: string;
  apps: { id: string; app: string; agreeSeconds: number; differSeconds: number }[];
  recoverableSeconds: number;
  overlapSeconds: number;
  duplicates: number;
  errors: number;
  denied: number;
};
export type TraceBatch = { id: string; fromMs: number; toMs: number; seconds: number };

export const traceBatches = () =>
  invoke<TraceBatch[]>("activity_trace", { request: { action: "list" } });
export const compareTrace = (selection: TraceSelection) =>
  invoke<TracePreview>("activity_trace", { request: { action: "preview", ...selection } });
export const importTrace = (selection: TraceSelection, token: string) =>
  invoke<{ addedSeconds: number }>("activity_trace", {
    request: { action: "confirm", ...selection, token },
  });
export const undoTrace = (id: string) =>
  invoke("activity_trace", { request: { action: "undo", id } });
