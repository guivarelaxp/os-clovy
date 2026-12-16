import { useLocale, useT } from "../../i18n";
import type { ActivityReport, TimelineStatsDto } from "../../lib/activity-timeline";
import { AppIcon } from "./AppIcon";
import { CATEGORY_COLOR_VARS, CATEGORY_LABEL_KEYS, formatDuration } from "./timeline-utils";

type TimelineStatsProps = {
  stats: TimelineStatsDto;
  report?: ActivityReport | null;
};

export function TimelineStats({ stats, report }: TimelineStatsProps) {
  const t = useT();
  const locale = useLocale();

  const active = report?.foregroundMs ?? stats.focusedMs;
  const idle = report?.idleMs ?? stats.idleMs;
  const away = report?.awayMs ?? stats.awayMs;
  const total = active + idle + away;
  const empty = total === 0 && report?.coverage.basicMs === 0 && report.coverage.recordedDays === 0;
  const metrics = [
    ["focused", active, "var(--brand)"],
    ["idle", idle, "var(--muted-foreground)"],
    ["away", away, "var(--border)"],
  ] as const;
  const parallel = (
    [
      ["meetings", report?.meetingMs ?? 0],
      ["agents", report?.agentMs ?? 0],
    ] as const
  ).filter(([, duration]) => duration > 0);
  const maxAppMs = Math.max(1, ...stats.topApps.map((a) => a.durationMs));

  return (
    <aside className="timeline-stats-panel" aria-label={t("activity.stats.categories")}>
      <section className="timeline-stats-summary" aria-label={t("activity.report.selected")}>
        {empty ? (
          <p>{t("activity.report.noData")}</p>
        ) : (
          <div className="timeline-stats-metrics">
            {metrics.map(([key, duration, backgroundColor]) => (
              <div key={key} className="timeline-metric-card" data-metric={key}>
                <span className="timeline-metric-label">{t(`activity.stats.${key}`)}</span>
                <span className="timeline-metric-value">{formatDuration(duration, locale)}</span>
                <div className="timeline-metric-bar-track" aria-hidden="true">
                  <div
                    className="timeline-metric-bar-fill"
                    style={{ width: `${(duration / Math.max(1, total)) * 100}%`, backgroundColor }}
                  />
                </div>
              </div>
            ))}
          </div>
        )}
        {parallel.length > 0 && (
          <div className="timeline-stats-parallel">
            {parallel.map(([key, duration]) => (
              <span className="timeline-parallel-pill" key={key}>
                {t(`activity.stats.${key}`)} {formatDuration(duration, locale)}
              </span>
            ))}
          </div>
        )}
      </section>
      {/* Category Distribution */}
      {stats.categories.length > 0 ? (
        <section className="timeline-stats-section">
          <h4 className="timeline-stats-heading">{t("activity.stats.categories")}</h4>
          {/* Stacked distribution bar */}
          <div className="timeline-category-stacked-bar">
            {stats.categories.map((cat) => {
              const widthPct = stats.focusedMs > 0 ? (cat.durationMs / stats.focusedMs) * 100 : 0;
              const color = CATEGORY_COLOR_VARS[cat.category] ?? "var(--brand)";
              const label = t(CATEGORY_LABEL_KEYS[cat.category]);

              return (
                <div
                  key={cat.category}
                  className="timeline-stacked-segment"
                  style={{
                    width: `${widthPct}%`,
                    backgroundColor: color,
                  }}
                  title={`${label}: ${formatDuration(cat.durationMs, locale)} (${Math.round(widthPct)}%)`}
                />
              );
            })}
          </div>

          {/* Category List */}
          <div className="timeline-categories-list">
            {stats.categories.map((cat) => {
              const color = CATEGORY_COLOR_VARS[cat.category] ?? "var(--brand)";
              const label = t(CATEGORY_LABEL_KEYS[cat.category]);
              const pct =
                stats.focusedMs > 0 ? Math.round((cat.durationMs / stats.focusedMs) * 100) : 0;

              return (
                <div key={cat.category} className="timeline-category-row">
                  <div className="timeline-category-row-header">
                    <span
                      className="timeline-category-dot"
                      style={{ backgroundColor: color }}
                      aria-hidden="true"
                    />
                    <span className="timeline-category-row-name">{label}</span>
                    <span className="timeline-category-row-time">
                      {formatDuration(cat.durationMs, locale)}
                    </span>
                    <span className="timeline-category-row-pct">{pct}%</span>
                  </div>
                  <div className="timeline-category-bar-track">
                    <div
                      className="timeline-category-bar-fill"
                      style={{
                        width: `${pct}%`,
                        backgroundColor: color,
                      }}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </section>
      ) : null}

      {/* Top Apps */}
      {stats.topApps.length > 0 ? (
        <section className="timeline-stats-section">
          <h4 className="timeline-stats-heading" id="timeline-top-apps-heading">
            {t("activity.stats.topApps")}
          </h4>
          <ul className="timeline-top-apps-list" aria-labelledby="timeline-top-apps-heading">
            {stats.topApps.map((app) => {
              const pctOfMax = Math.round((app.durationMs / maxAppMs) * 100);

              return (
                <li key={app.bundleId ?? `name:${app.appName}`} className="timeline-top-app-row">
                  <AppIcon bundleId={app.bundleId} size={20} />
                  <div className="timeline-top-app-body">
                    <div className="timeline-top-app-header">
                      <span className="timeline-top-app-name">{app.appName}</span>
                      <span className="timeline-top-app-time">
                        {formatDuration(app.durationMs, locale)}
                      </span>
                    </div>
                    <div className="timeline-top-app-track">
                      <div className="timeline-top-app-fill" style={{ width: `${pctOfMax}%` }} />
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      ) : null}
    </aside>
  );
}
