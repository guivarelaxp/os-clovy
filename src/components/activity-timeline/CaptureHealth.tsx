import { useEffect, useState } from "react";
import { formatDate, useLocale, useT } from "../../i18n";
import {
  activityStatus,
  onActivityState,
  type ActivityStatusDto,
} from "../../lib/activity-capture";
import { isMacLikePlatform } from "../../lib/platform";
import { openPrivacySettings } from "../../lib/tauri";
import { formatCoverage } from "./timeline-utils";

export function useCaptureStatus() {
  const [status, setStatus] = useState<ActivityStatusDto | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    let version = 0;
    let unlisten: (() => void) | undefined;
    const refresh = () => {
      const request = ++version;
      void activityStatus()
        .then((next) => {
          if (active && request === version) {
            setStatus(next);
            setFailed(false);
          }
        })
        .catch(() => {
          if (active && request === version) setFailed(true);
        });
    };
    void onActivityState((next) => {
      if (active) {
        version++;
        setStatus(next);
        setFailed(false);
      }
    })
      .then((stop) => {
        if (active) {
          unlisten = stop;
          refresh();
        } else stop();
      })
      .catch(() => {
        if (active) setFailed(true);
      });
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      unlisten?.();
      window.removeEventListener("focus", refresh);
    };
  }, []);
  return { status, setStatus, failed };
}

function localTime(value: string, withDay = true) {
  const d = new Date(value);
  return Number.isNaN(d.getTime())
    ? ""
    : formatDate(d, {
        ...(withDay ? ({ month: "short", day: "numeric" } as const) : {}),
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
      });
}

export function CaptureHealth({
  status,
  detail = false,
  openSettings,
}: {
  status: ActivityStatusDto;
  detail?: boolean;
  openSettings?: () => void;
}) {
  const t = useT();
  const { state, permissions, effectiveLevel, reason } = status;
  const mac = isMacLikePlatform();
  const missing = mac
    ? state.kind === "needsPermissions"
      ? state.missing
      : reason === "degraded"
        ? (["accessibility", "screenRecording"] as const).filter(
            (p) => permissions[p] !== "granted",
          )
        : []
    : [];
  const names = missing.map((p) => t(`activity.permissions.${p}.title`));
  const pane = missing[0];
  const warning =
    state.kind === "error" ||
    state.kind === "keyMissing" ||
    !!pane ||
    reason === "stalled" ||
    status.reducedQuality;
  let summary = "";
  if (status.manualPause)
    summary = status.pauseUntil
      ? t("activity.health.until", { time: localTime(status.pauseUntil, false) })
      : t("activity.status.pausedManual");
  else if (state.kind === "off") summary = t("activity.status.off");
  else if (state.kind === "paused")
    summary = t(
      (
        {
          manual: "activity.status.pausedManual",
          lowDisk: "activity.status.pausedLowDisk",
          workHours: "activity.status.pausedWorkHours",
          protectedVideo: "activity.status.pausedProtectedVideo",
        } as const
      )[state.reason],
    );
  else if (reason === "stalled") summary = t("activity.health.stalled");
  else if (reason === "key") summary = t("activity.health.unavailableKey");
  else if (state.kind === "error") summary = t("activity.health.storage");
  else if (state.kind === "keyMissing") summary = t("activity.health.unavailableKey");
  else if (state.kind === "locked" || reason === "locked") summary = t("activity.health.locked");
  else if (reason === "excluded") summary = t("activity.health.excluded");
  else if (reason === "unavailable") summary = t("activity.health.unavailable");
  else if (effectiveLevel)
    summary = t("activity.health.current", { level: t(`activity.health.${effectiveLevel}`) });
  else if (state.kind === "active") summary = t("activity.status.active");
  return (
    <>
      <div className="timeline-notice-text">
        <div role={warning ? "alert" : "status"}>
          {[
            summary,
            pane ? t("activity.status.needsPermissions", { missing: names.join(", ") }) : "",
            status.reducedQuality ? t("activity.health.quality") : "",
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
        <Evidence status={status} />
        {detail && status.lastTickAt ? (
          <div>{t("activity.health.tick", { time: localTime(status.lastTickAt) })}</div>
        ) : null}
        {detail && status.processedThrough ? (
          <div>{t("activity.health.processed", { time: localTime(status.processedThrough) })}</div>
        ) : null}
      </div>
      {!detail && pane ? (
        <button
          type="button"
          className="timeline-notice-action-btn"
          aria-label={t("activity.permissions.openSettingsAria", { permission: names[0] })}
          onClick={() => void openPrivacySettings(pane)}
        >
          {t("activity.permissions.openSettings")}
        </button>
      ) : openSettings ? (
        <button type="button" className="timeline-notice-action-btn" onClick={openSettings}>
          {t("activity.state.openSettings")}
        </button>
      ) : null}
    </>
  );
}

function Evidence({ status }: { status: ActivityStatusDto }) {
  const t = useT();
  const { coverage } = status;
  const locale = useLocale();
  const percent = (value: number, total: number) => formatCoverage(value / total, locale);
  const saved = status.lastStoredAt ?? status.lastFrameAt;
  return (
    <>
      {" "}
      <div>
        {saved
          ? t("activity.health.stored", { time: localTime(saved) })
          : status.storedUnavailable ||
              status.state.kind === "keyMissing" ||
              status.state.kind === "error"
            ? t("activity.health.storedUnavailable")
            : t("activity.health.empty")}
      </div>
      <div>
        {!coverage
          ? t("activity.health.unknown")
          : coverage.eligibleMs
            ? t("activity.health.coverage", {
                basic: percent(coverage.basicMs, coverage.eligibleMs),
                contextual:
                  coverage.contextualMs == null
                    ? "?"
                    : percent(coverage.contextualMs, coverage.eligibleMs),
                content: percent(coverage.contentMs, coverage.eligibleMs),
              })
            : t("activity.health.none")}
      </div>
    </>
  );
}

export function TodayEvidence({ status }: { status: ActivityStatusDto | null }) {
  return status?.supported ? <Evidence status={status} /> : null;
}

export function TodayCapture({
  onOpen,
  status,
  failed,
}: {
  onOpen?: () => void;
  status: ActivityStatusDto | null;
  failed: boolean;
}) {
  const t = useT();
  if (failed)
    return (
      <div className="timeline-notice-banner timeline-notice-warning" role="alert">
        {t("activity.health.unknown")}
      </div>
    );
  if (!status?.supported || !status.state) return null;
  const warning =
    status.state.kind !== "active" || status.reason === "degraded" || status.reducedQuality;
  return (
    <div
      className={`timeline-notice-banner ${warning ? "timeline-notice-warning" : "timeline-notice-muted"}`}
    >
      <CaptureHealth status={status} openSettings={onOpen} />
    </div>
  );
}
