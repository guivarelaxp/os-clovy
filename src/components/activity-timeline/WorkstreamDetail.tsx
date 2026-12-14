import type { ProjectResult } from "../../lib/day-intelligence";
import { IconChevronLeftSmall } from "central-icons/IconChevronLeftSmall";
import { Fragment } from "react";
import { useLocale, useT } from "../../i18n";
import { formatDuration } from "./timeline-utils";
import type { TimelineSpan } from "./workstream-timeline-layout";
import { spanLabels } from "./WorkstreamTimeline";

type WorkstreamDetailProps = {
  card: TimelineSpan;
  onBack: () => void;
  onProjects?: () => void;
};

/**
 * A selected workstream beside the grid: its active time, each sitting with
 * the breaks between them (or whole hours for records known only by hour),
 * and what was done, hour by hour.
 */
export function WorkstreamDetail({ card, onBack, onProjects }: WorkstreamDetailProps) {
  const t = useT();
  const locale = useLocale();
  const { workstream } = card;
  const notes = workstream.hours.filter((hour) => hour.note);

  return (
    <section className="workstream-detail" aria-label={t("activity.workstream.details")}>
      <button type="button" className="workstream-detail-back" onClick={onBack}>
        <IconChevronLeftSmall size={14} aria-hidden="true" />
        {t("activity.workstream.back")}
      </button>
      <div className="workstream-detail-heading">
        <span className="workstream-detail-kicker">{t("activity.workstream.kicker")}</span>
        <h3 className="workstream-detail-title">{workstream.title}</h3>
        <span className="workstream-detail-meta">
          <span className="workstream-detail-active">
            {t("activity.grid.active", {
              duration: formatDuration(card.activeMs, locale),
            })}
          </span>
          <span>{t("activity.detail.timeRange", spanLabels(card, locale))}</span>
        </span>
      </div>
      {workstream.summary ? (
        <p className="workstream-detail-summary">{workstream.summary}</p>
      ) : null}

      <div className="workstream-detail-section">
        <h4 className="workstream-detail-section-title">{t("activity.workstream.when")}</h4>
        <p className="workstream-detail-hint">{t("activity.workstream.whenHint")}</p>
        <ol className="workstream-detail-periods">
          {card.segments.map((segment, index) => {
            // A break is time with none of this workstream's work, which is
            // known only when all of it was located in sessions.
            const reachedMs = Math.max(
              ...card.segments.slice(0, index).map((earlier) => earlier.endMs),
            );
            const gapMs = !card.approximate && index > 0 ? segment.startMs - reachedMs : 0;
            return (
              <Fragment key={`${segment.kind}-${segment.startMs}`}>
                {gapMs > 0 ? (
                  <li className="workstream-detail-break">
                    {t("activity.workstream.break", { duration: formatDuration(gapMs, locale) })}
                  </li>
                ) : null}
                <li
                  className="workstream-detail-period"
                  data-approximate={segment.approximate || undefined}
                  data-testid="workstream-period"
                >
                  <span className="workstream-detail-period-range">
                    {t("activity.detail.timeRange", spanLabels(segment, locale))}
                  </span>
                  {segment.kind === "session" ? null : (
                    <>
                      <span className="workstream-detail-period-length">
                        {t(
                          segment.kind === "hour"
                            ? "activity.workstream.hourActive"
                            : "activity.workstream.hourUnlocated",
                          {
                            duration: formatDuration(
                              (segment.seconds != null
                                ? segment.seconds
                                : (segment.minutes ?? 0) * 60) * 1000,
                              locale,
                            ),
                          },
                        )}
                      </span>
                      <span className="ws-timeline-badge" title={t("activity.grid.byHourHint")}>
                        {t("activity.grid.byHour")}
                      </span>
                    </>
                  )}
                </li>
              </Fragment>
            );
          })}
        </ol>
      </div>

      {onProjects ? (
        <button type="button" className="btn btn-secondary" onClick={onProjects}>
          {t("dayIntelligence.report.projects")}
        </button>
      ) : null}
      {notes.length > 0 ? (
        <div className="workstream-detail-section">
          <h4 className="workstream-detail-section-title">{t("activity.workstream.done")}</h4>
          <ul className="workstream-detail-notes">
            {notes.map((hour) => (
              <li key={hour.hour}>{hour.note}</li>
            ))}
          </ul>
        </div>
      ) : null}
    </section>
  );
}

/** Projects use evidence identities independent of the generated workstream title. */
export function ProjectResults({ projects }: { projects: ProjectResult[] }) {
  const t = useT();
  const locale = useLocale();
  const duration = (n: number) => formatDuration(n, locale);
  return (
    <div className="report-content">
      <h4>{t("dayIntelligence.report.projects")}</h4>
      {projects.length === 0 ? <p>{t("dayIntelligence.report.none")}</p> : null}
      {projects.map((project) => {
        const hasSignals = project.sources.length > 0;
        return (
          <div className="report-period-row" key={project.name}>
            <h4>{project.name}</h4>
            <p>
              {t("dayIntelligence.report.source")} ·{" "}
              {[
                ...project.origins.map((o) => t(`activity.edit.origin.${o}`)),
                ...project.sources,
              ].join(", ")}
            </p>
            <p>
              {t("dayIntelligence.report.human", { time: duration(project.humanMs) })} ·{" "}
              {project.executionMs == null
                ? t("dayIntelligence.report.noExecution")
                : t("dayIntelligence.report.execution", {
                    time: duration(project.executionMs),
                  })}{" "}
              ·{" "}
              {t("dayIntelligence.report.wait", {
                time:
                  project.waitingMs == null
                    ? t("dayIntelligence.report.unknown")
                    : duration(project.waitingMs),
              })}
            </p>
            {hasSignals ? (
              <p>
                {t("dayIntelligence.report.attempts", {
                  failed: project.failed,
                  attempts: project.attempts,
                  interventions: project.interventions,
                  blocked: project.blocked,
                  reopened: project.reopened,
                })}
              </p>
            ) : null}
            <p>
              {project.completed
                ? t("dayIntelligence.report.validated", {
                    delivered: project.delivered,
                    completed: project.completed,
                  })
                : t("dayIntelligence.report.insufficient")}
            </p>
          </div>
        );
      })}
      {projects.some((p) => !p.sources.length) ? (
        <p>{t("dayIntelligence.report.noSource")}</p>
      ) : null}
    </div>
  );
}
