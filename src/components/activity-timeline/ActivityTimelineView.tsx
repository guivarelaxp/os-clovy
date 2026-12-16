import { useCurrentDataPartitionName } from "../../lib/data-partition";
import { useRef, useCallback, useEffect, useMemo, useState } from "react";
import { IconChevronLeftSmall } from "central-icons/IconChevronLeftSmall";
import { IconChevronRightSmall } from "central-icons/IconChevronRightSmall";
import { IconCircleInfo } from "central-icons/IconCircleInfo";
import { IconLock } from "central-icons/IconLock";
import { IconSettingsGear4 } from "central-icons/IconSettingsGear4";
import { useLocale, useT } from "../../i18n";
import { isSameLocalDay } from "../../lib/date-format";
import {
  activityTimeline,
  dayRange,
  onActivityTimelineUpdated,
  type ActivityTimelineDto,
  type ActivityReport,
  type ActivityCategory,
  type ActivityPeriod,
  type TimelineSearchResultDto,
} from "../../lib/activity-timeline";
import {
  dateOfDayKey,
  dayKey,
  onTodayOpenRequest,
  takePendingTodayOpen,
} from "../../lib/day-intelligence";
import { TodayCapture, TodayEvidence, useCaptureStatus } from "./CaptureHealth";
import { DaySummaryPanel } from "./DaySummaryPanel";
import { TimelineDayStrip } from "./TimelineDayStrip";
import { TimelineSearch } from "./TimelineSearch";
import { TimelineSessionDetail } from "./TimelineSessionDetail";
import { TimelineSessionList } from "./TimelineSessionList";
import { TimelineStats } from "./TimelineStats";
import { useScrollFade } from "../../lib/use-scroll-fade";
import { dimensionValue, intervalPosition, type Dimension } from "./lanes";
import {
  formatDuration,
  formatTime,
  CATEGORY_COLOR_VARS,
  CATEGORY_LABEL_KEYS,
  gapLabelKey,
  formatDayHeader,
} from "./timeline-utils";
import { useDayIntelligence } from "./use-day-intelligence";
import { useTimelineCanvas } from "./use-timeline-canvas";
import { WorkstreamDetail } from "./WorkstreamDetail";
import { layoutEmptyTimeline, layoutWorkstreamTimeline } from "./workstream-timeline-layout";
import { ObjectiveTimeline, WorkstreamTimeline } from "./WorkstreamTimeline";

export type ActivityTimelineViewProps = {
  onNavigateToSettings?: (tab?: "activity" | "models") => void;
};

type TodaySection = "timeline" | "summary";
/** The timeline as workstreams on the hour grid, or as captured sessions. */
type TimelineMode = "workstreams" | "sessions" | "objectives";
/** What the side panel shows instead of the day overview. */
type Selection = { kind: "session"; id: number } | { kind: "workstream"; id: number } | null;

export function ActivityTimelineView({ onNavigateToSettings }: ActivityTimelineViewProps) {
  const t = useT();
  const locale = useLocale();

  // A notification click may have asked for a day's summary before this
  // view mounted (it is lazy-loaded); later clicks arrive as requests.
  const [initialOpen] = useState(() => takePendingTodayOpen());
  const [selectedDate, setSelectedDate] = useState<Date>(
    () => (initialOpen && dateOfDayKey(initialOpen)) || new Date(),
  );
  const [section, setSection] = useState<TodaySection>(initialOpen ? "summary" : "timeline");
  const [timeline, setTimeline] = useState<ActivityTimelineDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const partition = useCurrentDataPartitionName();
  const [privacyVersion, invalidate] = useState(0);
  const [projects, setProjects] = useState(false);
  const [selection, setSelection] = useState<Selection>(null);
  const [period, setPeriod] = useState<ActivityPeriod>("day");
  const [mode, setMode] = useState<TimelineMode>("workstreams");
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  useEffect(
    () =>
      onTodayOpenRequest((day) => {
        const date = dateOfDayKey(day);
        if (!date) return;
        setSelection(null);
        setSelectedDate(date);
        setSection("summary");
      }),
    [],
  );

  const { status, failed } = useCaptureStatus();
  // A settings change can revoke the selected detail even on a past day.
  // Heartbeats with the same policy must not remount the explorer.
  const policy = JSON.stringify(status?.settings);
  const priorPolicy = useRef<string | undefined>(undefined);
  const reload = useRef<((privacy?: boolean) => Promise<void>) | undefined>(undefined);
  useEffect(() => {
    if (!policy) return;
    if (priorPolicy.current !== undefined && policy !== priorPolicy.current) {
      setSelection(null);
      setTimeline(null);
      setLoading(true);
      void reload.current?.(true);
    }
    priorPolicy.current = policy;
  }, [policy]);
  const isToday = isSameLocalDay(selectedDate, new Date());

  // Keep nowMs current every 10 seconds for today's now-cursor; other days
  // never show it, so they do not tick.
  useEffect(() => {
    if (!isToday) return;
    setNowMs(Date.now());
    const timer = setInterval(() => {
      setNowMs(Date.now());
    }, 10_000);
    return () => clearInterval(timer);
  }, [isToday]);

  // Compute local day bounds
  const requested = section === "timeline" && mode === "sessions" ? period : "day";
  const range = dayRange(selectedDate, requested);
  const dayStartMs = new Date(range.from).getTime();
  const dayEndMs = new Date(range.to).getTime();

  // Load timeline data for the selected day range
  useEffect(() => {
    let active = true;
    const currentRange = dayRange(selectedDate, requested);
    let version = 0;
    // Another day's sessions never show under this day's header.
    setTimeline(null);
    setLoading(true);

    const read = async () => {
      const request = ++version;
      try {
        const res = await activityTimeline(currentRange);
        if (!active || request !== version) return;
        setTimeline(res);
        setError(null);
      } catch (err: unknown) {
        if (!active || request !== version) return;
        const msg =
          err && typeof err === "object" && "message" in err && typeof err.message === "string"
            ? err.message
            : t("activity.state.unknownError");
        setError(msg);
      } finally {
        if (active && request === version) setLoading(false);
      }
    };

    let inFlight: Promise<void> | undefined;
    let queued = false;
    const load = (privacy = false): Promise<void> => {
      // Revoke the pending response immediately, even when its replacement must wait.
      if (privacy) version++;
      if (inFlight) {
        queued = true;
        return inFlight;
      }
      inFlight = read().finally(() => {
        inFlight = undefined;
        if (active && queued) {
          queued = false;
          return load();
        }
      });
      return inFlight;
    };
    reload.current = load;
    void load();

    // Listen to background ETL completion events
    let unlisten: (() => void) | undefined;
    void onActivityTimelineUpdated((privacy) => {
      if (!active) return;
      if (privacy) {
        setSelection(null);
        setTimeline(null);
        setLoading(true);
        invalidate((version) => version + 1);
      }
      void load(privacy);
    }).then((fn) => {
      if (active) unlisten = fn;
      else fn();
    });

    // When viewing today, also refetch every 30s so the active session grows
    let intervalTimer: number | undefined;
    if (isToday) {
      intervalTimer = window.setInterval(() => {
        void load();
      }, 30_000);
    }

    return () => {
      active = false;
      reload.current = undefined;
      unlisten?.();
      clearInterval(intervalTimer);
    };
  }, [selectedDate, isToday, t, requested]);

  const day = dayKey(selectedDate);
  const intelligence = useDayIntelligence(day);
  const workstreams = intelligence.data?.workstreams;
  const gridNowMs = isToday ? nowMs : null;
  const canvas = useTimelineCanvas();
  const layout = useMemo(
    () =>
      layoutWorkstreamTimeline(workstreams ?? [], {
        dayStartMs,
        dayEndMs,
        nowMs: gridNowMs,
        canvasHeight: canvas.canvasHeight,
        minCardHeight: canvas.minCardHeight,
        cardGap: canvas.cardGap,
        textScale: canvas.textScale,
      }),
    [
      workstreams,
      dayStartMs,
      dayEndMs,
      gridNowMs,
      canvas.canvasHeight,
      canvas.minCardHeight,
      canvas.cardGap,
      canvas.textScale,
    ],
  );
  const sessions = timeline?.sessions;
  // No workstream yet: the same hour rail, empty, around what was captured.
  const emptyLayout = useMemo(
    () =>
      layoutEmptyTimeline(
        (sessions ?? []).map((session) => ({
          startMs: Date.parse(session.startedAt),
          endMs: Date.parse(session.endedAt),
        })),
        { dayStartMs, dayEndMs, nowMs: gridNowMs, canvasHeight: canvas.canvasHeight },
      ),
    [sessions, dayStartMs, dayEndMs, gridNowMs, canvas.canvasHeight],
  );
  // A selection is the whole workstream, whichever of its cards was clicked.
  const selectedCard =
    selection?.kind === "workstream"
      ? layout.workstreams.find((span) => span.workstream.id === selection.id)
      : undefined;

  // Escape returns the side panel to the day overview.
  useEffect(() => {
    if (selection === null) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !event.defaultPrevented &&
        !document.querySelector('[role="dialog"][aria-modal="true"]')
      )
        setSelection(null);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [selection]);

  // A selection belongs to one day: changing the day by hand clears it.
  const handlePrevDay = () => {
    setSelection(null);
    setSelectedDate((prev) => new Date(prev.getFullYear(), prev.getMonth(), prev.getDate() - 1));
  };

  const handleNextDay = () => {
    if (isToday) return;
    setSelection(null);
    setSelectedDate((prev) => new Date(prev.getFullYear(), prev.getMonth(), prev.getDate() + 1));
  };

  const handleJumpToday = () => {
    setSelection(null);
    setSelectedDate(new Date());
  };

  const handleSelectSearchResult = (result: TimelineSearchResultDto) => {
    const resultDate = new Date(result.seenAt);
    setSelectedDate(resultDate);
    setSelection({ kind: "session", id: result.sessionId });
  };

  const selectSession = (id: number) => setSelection({ kind: "session", id });
  const toggleWorkstream = useCallback(
    (id: number) =>
      setSelection((current) =>
        current?.kind === "workstream" && current.id === id ? null : { kind: "workstream", id },
      ),
    [],
  );
  const selectedSessionId = selection?.kind === "session" ? selection.id : null;

  // Header date display string
  const dateHeading = isToday
    ? t("activity.timeline.title")
    : formatDayHeader(selectedDate, locale);

  const availability = timeline?.availability;
  const objectiveData = timeline?.report?.objectives;
  const reloadTimeline = async () => {
    await reload.current?.();
  };

  return (
    <main className="activity-timeline-view" aria-label={t("activity.timeline.title")}>
      {/* Top Header */}
      <header className="timeline-header">
        <div className="timeline-header-day-nav">
          <button
            type="button"
            className="timeline-nav-arrow-btn"
            onClick={handlePrevDay}
            aria-label={t("activity.timeline.prevDay")}
          >
            <IconChevronLeftSmall size={16} />
          </button>

          <h2 className="timeline-day-title">{dateHeading}</h2>

          <button
            type="button"
            className="timeline-nav-arrow-btn"
            onClick={handleNextDay}
            disabled={isToday}
            aria-label={t("activity.timeline.nextDay")}
          >
            <IconChevronRightSmall size={16} />
          </button>

          {!isToday ? (
            <button type="button" className="timeline-jump-today-btn" onClick={handleJumpToday}>
              {t("activity.timeline.jumpToday")}
            </button>
          ) : null}
        </div>

        <div className="timeline-header-actions">
          <div
            className="timeline-section-tabs"
            role="tablist"
            aria-label={t("dayIntelligence.tabs.label")}
          >
            {(["timeline", "summary"] as const).map((id) => (
              <button
                key={id}
                type="button"
                role="tab"
                className="timeline-section-tab"
                aria-selected={section === id}
                data-active={section === id || undefined}
                onClick={() => {
                  setProjects(false);
                  setSection(id);
                }}
              >
                {id === "timeline"
                  ? t("dayIntelligence.tab.timeline")
                  : t("dayIntelligence.tab.summary")}
              </button>
            ))}
          </div>
          <TimelineSearch
            key={JSON.stringify([partition, policy, privacyVersion])}
            onSelectResult={(result) => {
              setSection("timeline");
              handleSelectSearchResult(result);
            }}
          />
        </div>
      </header>

      {isToday &&
      availability !== "unsupported" &&
      availability !== "keyMissing" &&
      availability !== "error" &&
      !error &&
      timeline?.captureEnabled ? (
        <TodayCapture
          status={status}
          failed={failed}
          onOpen={onNavigateToSettings ? () => onNavigateToSettings("activity") : undefined}
        />
      ) : null}
      {/* Main Body depending on state */}
      {loading && !timeline ? (
        <div className="timeline-loading-state">
          <span className="dot-spinner" aria-hidden="true" />
        </div>
      ) : availability === "neverEnabled" ? (
        <section className="timeline-empty-state" aria-labelledby="timeline-empty-title">
          <div className="timeline-empty-card">
            <div className="timeline-empty-icon-wrap" aria-hidden="true">
              <IconLock size={28} />
            </div>
            <h3 id="timeline-empty-title" className="timeline-empty-title">
              {t("activity.emptyState.title")}
            </h3>
            <p className="timeline-empty-description">{t("activity.emptyState.description")}</p>
            {onNavigateToSettings ? (
              <button
                type="button"
                className="primary-action primary-solid timeline-empty-action-btn"
                onClick={() => onNavigateToSettings("activity")}
              >
                {t("activity.emptyState.turnOn")}
              </button>
            ) : null}
          </div>
        </section>
      ) : availability === "unsupported" ? (
        <section className="timeline-empty-state" aria-labelledby="timeline-unsupported-title">
          <div className="timeline-empty-card">
            <div className="timeline-empty-icon-wrap" aria-hidden="true">
              <IconCircleInfo size={28} />
            </div>
            <h3 id="timeline-unsupported-title" className="timeline-empty-title">
              {t("activity.unsupported.title")}
            </h3>
            <p className="timeline-empty-description">{t("activity.unsupported.description")}</p>
          </div>
        </section>
      ) : (
        <div className="timeline-content-body">
          {/* Banner notices for error, keyMissing, or capture disabled */}
          {availability === "keyMissing" ? (
            <div className="timeline-notice-banner timeline-notice-warning" role="alert">
              <IconCircleInfo size={16} aria-hidden="true" />
              <div className="timeline-notice-text">
                {t("activity.state.keyMissingNotice")}
                {isToday ? <TodayEvidence status={status} /> : null}
              </div>
              {onNavigateToSettings ? (
                <button
                  type="button"
                  className="timeline-notice-action-btn"
                  onClick={() => onNavigateToSettings("activity")}
                >
                  <IconSettingsGear4 size={14} aria-hidden="true" />
                  {t("activity.state.openSettings")}
                </button>
              ) : null}
            </div>
          ) : availability === "error" || error ? (
            <div className="timeline-notice-banner timeline-notice-error" role="alert">
              <IconCircleInfo size={16} aria-hidden="true" />
              <div className="timeline-notice-text">
                {timeline?.message === "stalled"
                  ? t("activity.health.stalled")
                  : timeline?.message === "storage"
                    ? t("activity.health.storage")
                    : timeline?.message === "key"
                      ? t("activity.health.unavailableKey")
                      : t("activity.state.errorNotice", {
                          message: timeline?.message || error || t("activity.state.unknownError"),
                        })}
                {isToday ? <TodayEvidence status={status} /> : null}
              </div>
              {onNavigateToSettings ? (
                <button
                  type="button"
                  className="timeline-notice-action-btn"
                  onClick={() => onNavigateToSettings("activity")}
                >
                  <IconSettingsGear4 size={14} aria-hidden="true" />
                  {t("activity.state.openSettings")}
                </button>
              ) : null}
            </div>
          ) : timeline && !timeline.captureEnabled ? (
            <div className="timeline-notice-banner timeline-notice-muted">
              <IconCircleInfo size={15} aria-hidden="true" />
              <div className="timeline-notice-text">
                {t("activity.timeline.capturePausedHint")}
                {isToday ? <TodayEvidence status={status} /> : null}
              </div>
            </div>
          ) : null}

          {objectiveData?.stale ? (
            <div className="timeline-notice-banner timeline-notice-muted" role="status">
              {t("activity.edit.stale")}
            </div>
          ) : null}
          {objectiveData?.intent &&
          (objectiveData.intent.reminder ||
            ["sleep", "scheduled", "absence"].includes(objectiveData.intent.reason ?? "")) &&
          (mode !== "objectives" || section !== "timeline") ? (
            <div className="timeline-notice-banner timeline-notice-muted" role="status">
              <span>
                {t(
                  objectiveData.intent.reminder ? "activity.edit.reminder" : "activity.edit.notice",
                )}
              </span>
              <button
                type="button"
                className="timeline-notice-action-btn"
                onClick={() => {
                  setSelection(null);
                  setSection("timeline");
                  setMode("objectives");
                }}
              >
                {t("activity.edit.open")}
              </button>
            </div>
          ) : null}
          {section === "summary" ? (
            <DaySummaryPanel
              key={JSON.stringify([day, partition, policy, privacyVersion])}
              day={day}
              initialProjects={projects}
              onInspect={(id) => {
                setPeriod("day");
                setMode("objectives");
                selectSession(id);
                setSection("timeline");
              }}
              onNavigateToSettings={onNavigateToSettings}
            />
          ) : (
            /* Main column (grid of workstreams, or captured sessions) + side panel */
            <div className="timeline-lower-grid">
              <div className="timeline-list-column">
                <fieldset className="timeline-mode-switch" aria-label={t("activity.view.label")}>
                  {(["workstreams", "objectives", "sessions"] as const)
                    .filter((id) => id !== "objectives" || objectiveData)
                    .map((id) => (
                      <button
                        key={id}
                        type="button"
                        className="timeline-section-tab"
                        aria-pressed={mode === id}
                        data-active={mode === id || undefined}
                        onClick={() => {
                          setSelection(null);
                          setMode(id);
                        }}
                      >
                        {t(`activity.view.${id}`)}
                      </button>
                    ))}
                </fieldset>
                {mode === "objectives" && objectiveData && timeline ? (
                  <ObjectiveTimeline
                    data={objectiveData}
                    sessions={timeline.sessions}
                    onSelect={selectSession}
                    selected={selectedSessionId}
                    reload={reloadTimeline}
                    documents={Boolean(
                      status?.settings?.captureFields?.document &&
                        status.settings.captureLevel !== "basic",
                    )}
                  />
                ) : mode === "sessions" ? (
                  timeline?.report ? (
                    <ReportExplorer
                      timeline={timeline}
                      report={timeline.report}
                      period={period}
                      selected={selectedSessionId}
                      from={dayStartMs}
                      to={dayEndMs}
                      onSelect={selectSession}
                      onPeriod={(value) => {
                        setSelection(null);
                        setPeriod(value);
                      }}
                    />
                  ) : timeline ? (
                    <>
                      <TimelineDayStrip
                        sessions={timeline.sessions}
                        gaps={timeline.gaps}
                        dayStartMs={dayStartMs}
                        dayEndMs={dayEndMs}
                        from={range.from}
                        to={range.to}
                        selectedSessionId={selectedSessionId}
                        onSelectSession={selectSession}
                        nowMs={nowMs}
                        isToday={isToday}
                      />
                      <TimelineSessionList
                        sessions={timeline.sessions}
                        gaps={timeline.gaps}
                        selectedSessionId={selectedSessionId}
                        onSelectSession={selectSession}
                      />
                    </>
                  ) : null
                ) : layout.cards.length > 0 ? (
                  <WorkstreamTimeline
                    viewportRef={canvas.ref}
                    layout={layout}
                    textScale={canvas.textScale}
                    onClearSelection={() => setSelection(null)}
                    nowMs={gridNowMs}
                    selectedId={selectedCard ? selectedCard.workstream.id : null}
                    onSelect={toggleWorkstream}
                  />
                ) : !intelligence.loaded ? (
                  <div className="timeline-loading-state">
                    <span className="dot-spinner" aria-hidden="true" />
                  </div>
                ) : (
                  /* No workstream yet: say why over the empty grid; the captured
                     sessions stay under Sessions. */
                  <>
                    {intelligence.error ||
                    (timeline && timeline.sessions.length > 0) ||
                    (intelligence.data && intelligence.data.provider !== "ready") ? (
                      <div className="timeline-notice-banner timeline-notice-muted">
                        <IconCircleInfo size={15} aria-hidden="true" />
                        <span className="timeline-notice-text">
                          {intelligence.error
                            ? t("activity.grid.loadError", { message: intelligence.error })
                            : intelligence.data?.provider === "missing" ||
                                intelligence.data?.provider === "insufficient"
                              ? t("activity.grid.noProvider")
                              : t("activity.grid.pending")}
                        </span>
                        {!intelligence.error &&
                        intelligence.data?.provider !== "ready" &&
                        intelligence.data &&
                        onNavigateToSettings ? (
                          <button
                            type="button"
                            className="timeline-notice-action-btn"
                            onClick={() => onNavigateToSettings("models")}
                          >
                            <IconSettingsGear4 size={14} aria-hidden="true" />
                            {t("activity.grid.chooseProvider")}
                          </button>
                        ) : null}
                      </div>
                    ) : timeline ? (
                      <div className="timeline-empty-message">
                        <p>{t("activity.timeline.emptyDay")}</p>
                      </div>
                    ) : null}
                    {emptyLayout.hours.length > 0 ? (
                      <WorkstreamTimeline
                        viewportRef={canvas.ref}
                        layout={emptyLayout}
                        textScale={canvas.textScale}
                        onClearSelection={() => setSelection(null)}
                        nowMs={gridNowMs}
                        selectedId={null}
                        onSelect={toggleWorkstream}
                      />
                    ) : null}
                  </>
                )}
              </div>

              {selectedSessionId !== null ? (
                <div className="timeline-detail-column">
                  <TimelineSessionDetail
                    key={selectedSessionId}
                    editor={
                      objectiveData && timeline?.report
                        ? {
                            data: objectiveData,
                            from: timeline.report.coverage.fromMs,
                            to: timeline.report.coverage.toMs,
                            reload: reloadTimeline,
                          }
                        : undefined
                    }
                    sessionId={selectedSessionId}
                    selected={
                      timeline?.report
                        ? timeline.sessions.find((s) => s.id === selectedSessionId)
                        : undefined
                    }
                    onClose={() => setSelection(null)}
                  />
                </div>
              ) : selectedCard ? (
                <div className="timeline-detail-column">
                  <WorkstreamDetail
                    onProjects={() => {
                      setProjects(true);
                      setSection("summary");
                    }}
                    card={selectedCard}
                    onBack={() => setSelection(null)}
                  />
                </div>
              ) : timeline?.stats ? (
                <div className="timeline-stats-column">
                  <TimelineStats stats={timeline.stats} report={timeline.report} />
                </div>
              ) : null}
            </div>
          )}
        </div>
      )}
    </main>
  );
}
type ReportProps = {
  timeline: ActivityTimelineDto;
  report: ActivityReport;
  period: ActivityPeriod;
  onPeriod: (value: ActivityPeriod) => void;
  selected: number | null;
  onSelect: (id: number) => void;
  from: number;
  to: number;
};
function ReportExplorer({
  timeline,
  report,
  period,
  onPeriod,
  selected,
  onSelect,
  from,
  to,
}: ReportProps) {
  const [layout, setLayout] = useState<"lanes" | "list">("lanes");
  const [dimension, setDimension] = useState<Dimension>("app");
  const t = useT();
  const locale = useLocale();
  const ref = useRef<HTMLDivElement>(null);
  const fade = useScrollFade(ref);
  const dimensions = (["app", "category", "domain", "page", "workspace", "file"] as const).filter(
    (key) => key === "app" || timeline.sessions.some((s) => dimensionValue(s, key, report)),
  );
  const by = dimensions.includes(dimension) ? dimension : "app";
  const labels = Array.from(
    new Set(
      timeline.sessions
        .map((s) => dimensionValue(s, by, report))
        .filter((label): label is string => Boolean(label)),
    ),
  );
  const [choice, setChoice] = useState("");
  const filter = labels.includes(choice) ? choice : "";
  const date = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" });
  const time = (ms: number) =>
    (period === "day" ? "" : `${date.format(ms)} · `) +
    formatTime(new Date(ms).toISOString(), locale);
  const title = (key: string) =>
    key && by === "category" ? t(CATEGORY_LABEL_KEYS[key as ActivityCategory]) : key;
  const items = [
    ...timeline.sessions
      .filter((s) => !filter || dimensionValue(s, by, report) === filter)
      .map((s) => ({
        key: `session-${s.id}`,
        session: s,
        start: Date.parse(s.startedAt),
        end: Date.parse(s.endedAt),
        label: s.appName,
        description:
          by === "app"
            ? (s.context ?? s.windowTitle ?? t(CATEGORY_LABEL_KEYS[s.category]))
            : title(dimensionValue(s, by, report) ?? "") || s.appName,
        color: CATEGORY_COLOR_VARS[s.category],
      })),
    ...timeline.gaps.map((g) => ({
      key: `gap-${g.id}-${g.startedAt}`,
      session: null,
      start: Date.parse(g.startedAt),
      end: Date.parse(g.endedAt),
      label: t(gapLabelKey(g.kind, g.pauseReason)),
      description: "",
      color: "var(--muted-foreground)",
    })),
    ...report.parallel
      .filter((p) => p.state !== "inactive")
      .map((p) => ({
        key: `${p.signal}-${p.startMs}-${p.appName}-${p.state}`,
        session: null,
        start: p.startMs,
        end: p.endMs,
        label: [p.appName, t(`activity.report.${p.signal}`)].filter(Boolean).join(" · "),
        description: [
          t(`activity.report.${p.state}`),
          t(
            p.signal === "agent" || p.signal === "meeting"
              ? "activity.report.parallel"
              : "activity.report.source",
          ),
        ].join(" · "),
        color: "var(--activity-meeting)",
      })),
  ].sort((a, b) => a.start - b.start);
  const min = items[0]?.start ?? to;
  const max = items.reduce((value, item) => Math.max(value, item.end), min);
  const left = Math.max(from, min);
  const right = Math.min(to, max);
  return (
    <>
      {report.originExpired ? <p role="status">{t("dayIntelligence.report.expiry")}</p> : null}
      <div className="timeline-report-tools">
        <select
          aria-label={t("activity.report.period")}
          value={period}
          onChange={(e) => onPeriod(e.target.value as ActivityPeriod)}
        >
          {(["day", "week", "month"] as const).map((p) => (
            <option key={p} value={p}>
              {t(`activity.report.${p}`)}
            </option>
          ))}
        </select>
        <select
          aria-label={t("activity.report.dimension")}
          value={by}
          onChange={(e) => {
            setDimension(e.target.value as Dimension);
            setChoice("");
          }}
        >
          {dimensions.map((key) => (
            <option key={key} value={key}>
              {t(`activity.report.${key}`)}
            </option>
          ))}
        </select>
        {labels.length > 0 ? (
          <select
            aria-label={t(`activity.report.${by}`)}
            value={filter}
            onChange={(e) => setChoice(e.target.value)}
          >
            <option value="">{t("activity.report.all")}</option>
            {labels.map((label) => (
              <option key={label} value={label}>
                {title(label)}
              </option>
            ))}
          </select>
        ) : null}
        <div className="timeline-section-tabs">
          {(["lanes", "list"] as const).map((key) => (
            <button
              type="button"
              key={key}
              className="timeline-section-tab"
              aria-pressed={layout === key}
              data-active={layout === key || undefined}
              onClick={() => setLayout(key)}
            >
              {t(`activity.report.${key}`)}
            </button>
          ))}
        </div>
      </div>
      <div
        ref={ref}
        className="timeline-session-list timeline-report-rows scroll-fade-mask"
        {...fade.props}
      >
        {period === "day" ? (
          <details className="timeline-overview">
            <summary>{t("activity.report.strip")}</summary>
            <TimelineDayStrip
              sessions={timeline.sessions}
              gaps={timeline.gaps}
              dayStartMs={from}
              dayEndMs={to}
              from={new Date(from).toISOString()}
              to={new Date(to).toISOString()}
              selectedSessionId={selected}
              onSelectSession={onSelect}
              nowMs={Date.now()}
              isToday={Date.now() >= from && Date.now() < to}
            />
          </details>
        ) : null}
        <div className="timeline-axis">
          <span>
            {period === "day" ? date.format(from) : `${date.format(from)} - ${date.format(to - 1)}`}
          </span>
          <span>{t("activity.report.selected")}</span>
        </div>
        {items.length === 0 ? <p>{t("activity.report.noData")}</p> : null}
        {layout === "lanes" && left < right ? (
          <div className="timeline-axis">
            <span>{time(left)}</span>
            <span>{time(right)}</span>
          </div>
        ) : null}
        {items.map(({ key, session, start, end, label, description, color }) => {
          const duration =
            end === start ? t("activity.report.observation") : formatDuration(end - start, locale);
          const content = (
            <>
              <span className="timeline-report-line">
                <span>{label}</span>
                <span>{duration}</span>
              </span>
              <span className="timeline-report-line">
                <span>{description}</span>
                <span>
                  {time(start)} - {time(end)}
                </span>
              </span>
              {layout === "lanes" && end > start ? (
                <span className="timeline-report-track" aria-hidden="true">
                  <span
                    style={{ ...intervalPosition(start, end, left, right), backgroundColor: color }}
                  />
                </span>
              ) : null}
            </>
          );
          return session ? (
            <button
              type="button"
              className="timeline-report-row"
              key={key}
              aria-pressed={selected === session.id}
              onClick={() => onSelect(session.id)}
            >
              {content}
            </button>
          ) : (
            <div key={key} className="timeline-report-row">
              {content}
            </div>
          );
        })}
      </div>
    </>
  );
}
