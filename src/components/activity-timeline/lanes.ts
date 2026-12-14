import type { ActivityReport, TimelineSessionDto } from "../../lib/activity-timeline";
import type { ReactNode } from "react";
import type { MessageKey } from "../../i18n";
import { CODING_AGENT_LANE } from "../coding-agents/CodingAgentLane";

export type TimelineLaneProps = {
  /** The selected day's range, RFC 3339 (local midnight to next local midnight). */
  from: string;
  to: string;
  dayStartMs: number;
  dayEndMs: number;
  /** Returns a 0..1 fraction of the day for a timestamp in milliseconds. */
  xForTime(ms: number): number;
};

/**
 * Extension point for extra lanes drawn under the sessions lane on the same
 * 24-hour scale (for example the coding-agent lane). A lane fetches its own
 * data for `from`..`to` and positions items with `xForTime`.
 */
export type TimelineLane = {
  id: string;
  /** Catalog key of the lane's name (en and pt-BR). */
  label: MessageKey;
  render: (props: TimelineLaneProps) => ReactNode;
};

/** Registered extra lanes, rendered in order. */
export const EXTRA_TIMELINE_LANES: TimelineLane[] = [CODING_AGENT_LANE];

export type Dimension = "app" | "category" | "workspace" | "domain" | "page" | "file";
export function dimensionValue(
  session: TimelineSessionDto,
  key: Dimension,
  report: ActivityReport,
) {
  switch (key) {
    case "app":
      return session.appName;
    case "category":
      return session.category;
    case "file":
      return report.documents?.[session.id];
    case "page":
      return session.windowTitle;
    default:
      return session.contextKind === key ? session.context : null;
  }
}
export function intervalPosition(start: number, end: number, from: number, to: number) {
  const at = (n: number) => Math.max(0, Math.min(1, (n - from) / Math.max(1, to - from)));
  return { left: `${100 * at(start)}%`, width: `${100 * Math.max(0, at(end) - at(start))}%` };
}
