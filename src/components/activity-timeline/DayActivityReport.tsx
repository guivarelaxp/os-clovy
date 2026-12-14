import { useCallback, useEffect, useRef, useState } from "react";
import { useT, useLocale } from "../../i18n";
import {
  compareCalendar,
  loadDayInsights,
  type CalendarChoice,
  type DayCalendar,
  type DayInsights,
  type ProjectHistory,
  type DayMeasurement,
  type Goal,
  type ReportPeriod,
  type ReportUpdate,
} from "../../lib/day-intelligence";
import { formatDuration, formatTime } from "./timeline-utils";
import { ProjectResults } from "./WorkstreamDetail";

const views = ["focus", "compare", "calendar", "projects", "review"] as const;
const roles = ["focus", "neutral", "distraction"] as const;
const periods = ["day", "week", "month", "year"] as const;
type View = (typeof views)[number];
type Write = (update: ReportUpdate) => void;
type Inspect = (sessionId: number) => void;
function useFormats() {
  const locale = useLocale();
  const date = new Intl.DateTimeFormat(locale, { dateStyle: "medium" });
  const time = (n: number) => formatTime(new Date(n).toISOString(), locale);
  return {
    duration: (n: number) => formatDuration(n, locale),
    clock: ({ startMs, endMs }: { startMs: number; endMs: number }) =>
      `${time(startMs)} - ${time(endMs)}`,
    date: (n: number) => date.format(n),
    ratio: (n: number | null) =>
      n == null
        ? "·"
        : new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 1 }).format(n),
  };
}
function Coverage({ measurement }: { measurement: DayMeasurement }) {
  const t = useT();
  const { duration, ratio } = useFormats();
  const c = measurement.coverage;
  if (c.basic === null)
    return (
      <p>
        {t(
          c.reason === "expired"
            ? "dayIntelligence.report.expired"
            : "dayIntelligence.report.noCoverage",
        )}
      </p>
    );
  return (
    <p>
      <strong>
        {t(
          c.basic === 1 && !c.expiredMs
            ? "dayIntelligence.report.full"
            : "dayIntelligence.report.partial",
        )}
      </strong>
      {" · "}
      {t("dayIntelligence.report.coverage", {
        basic: ratio(c.basic),
        content: ratio(c.content),
        eligible: duration(c.eligibleMs),
      })}
      {c.importedOnlyMs > 0 && (
        <>
          {" · "}
          {t("dayIntelligence.report.trace", {
            duration: duration(c.importedOnlyMs),
            combined: ratio(c.combined),
          })}
        </>
      )}
    </p>
  );
}

export function DayActivityReport({
  day,
  measurement,
  inspect,
  initial,
}: {
  day: string;
  measurement: DayMeasurement;
  inspect?: Inspect;
  initial?: View;
}) {
  const t = useT();
  const { duration } = useFormats();
  const [view, setView] = useState<View>(initial ?? "focus");
  const [data, setData] = useState<DayInsights>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<"retry" | "writeError">();
  const [period, setPeriod] = useState<ReportPeriod>("day");
  const serial = useRef(0);
  const read = useCallback(
    async (range: ReportPeriod, update?: ReportUpdate) => {
      const id = ++serial.current;
      setPending(true);
      setError(undefined);
      try {
        const result = await loadDayInsights(day, range, update);
        if (id === serial.current) {
          setData(result);
          setPeriod(range);
        }
      } catch {
        if (id === serial.current) {
          setError(update ? "writeError" : "retry");
          if (!update) setData(undefined);
        }
      } finally {
        if (id === serial.current) setPending(false);
      }
    },
    [day],
  );
  useEffect(() => {
    void read("day");
    return () => {
      serial.current++;
    };
  }, [read]);
  const write: Write = (update) => void read(period, update);
  const m = data?.measurement ?? measurement;
  return (
    <section
      className="day-summary-section day-report"
      aria-label={t("dayIntelligence.panels.title")}
    >
      <div className="report-nav">
        {views.map((id) => (
          <button
            key={id}
            type="button"
            className="btn btn-secondary"
            aria-pressed={view === id}
            onClick={() => setView(id)}
          >
            {t(`dayIntelligence.report.${id}`)}
          </button>
        ))}
      </div>
      <Coverage measurement={m} />
      {m.originExpired || measurement.originExpired ? (
        <p role="status">{t("dayIntelligence.report.expiry")}</p>
      ) : null}
      {m.foregroundMs > 0 ? (
        <p>
          {t("dayIntelligence.report.allocation", {
            observed: duration(m.observedMs),
            estimable: duration(m.estimableMs),
            unknown: duration(m.unassignedMs),
          })}
        </p>
      ) : (
        <p>{t("dayIntelligence.report.none")}</p>
      )}
      {m.stale || measurement.stale ? (
        <p role="status" className="report-warning">
          {t("dayIntelligence.report.stale")}
        </p>
      ) : null}
      {error ? (
        <div role="alert">
          {t(`dayIntelligence.report.${error}`)}{" "}
          <button type="button" className="btn btn-secondary" onClick={() => void read(period)}>
            {t("common.retry")}
          </button>
        </div>
      ) : null}
      {pending ? <p role="status">{t("dayIntelligence.report.loading")}</p> : null}
      {view === "calendar" ? <Calendar day={day} /> : null}
      {data && view === "focus" ? (
        <Focus trends={data.trends} write={write} pending={pending} />
      ) : null}
      {data && view === "compare" ? (
        <Compare data={data} period={period} pending={pending} change={read} />
      ) : null}
      {data && view === "projects" ? (
        <div className="report-content">
          <PeriodPicker period={period} pending={pending} change={read} />
          <ProjectResults projects={data.projects} />
          <History rows={data.history ?? []} />
        </div>
      ) : null}
      {data && view === "review" ? (
        <Review
          stats={data.calibration}
          write={write}
          revision={data.measurement.revision}
          inspect={inspect}
          pending={pending}
        />
      ) : null}
    </section>
  );
}

function Focus({
  trends,
  write,
  pending,
}: {
  trends: DayInsights["trends"];
  write: Write;
  pending: boolean;
}) {
  const t = useT();
  const { duration, clock } = useFormats();
  const empty: Goal = { tag: "", role: "neutral", minimum: null, maximum: null };
  const [draft, set] = useState<Goal>(empty);
  const tag = useRef<HTMLInputElement>(null);
  const [expanded, expand] = useState(false);
  const invalid = draft.minimum != null && draft.maximum != null && draft.minimum > draft.maximum;
  const role = (name: Goal["role"]) =>
    t(name === "focus" ? "dayIntelligence.report.focusRole" : `dayIntelligence.report.${name}`);
  const switches = (
    r: Pick<typeof trends, "appSwitches" | "objectiveSwitches" | "interruptions" | "returns">,
  ) =>
    t("dayIntelligence.report.switches", {
      apps: r.appSwitches,
      objectives: r.objectiveSwitches,
      interruptions: r.interruptions,
      returns: r.returns,
    });
  return (
    <div className="report-content">
      <h4>{t("dayIntelligence.report.goals")}</h4>
      {trends.goals.map((g) => (
        <div className="report-line" key={g.tag}>
          <div>
            <strong>
              {g.tag} · {role(g.role)} ·{" "}
              {trends.available ? duration(g.actualMs) : t("dayIntelligence.report.unknown")}
            </strong>
            <p>
              {t("dayIntelligence.report.limits", {
                min: g.minimum == null ? "-" : duration(g.minimum * 60000),
                max: g.maximum == null ? "-" : duration(g.maximum * 60000),
              })}
            </p>
          </div>
          {g.minimum != null || g.maximum != null ? (
            <span>
              {t(
                g.met == null
                  ? "dayIntelligence.report.pendingGoal"
                  : g.met
                    ? "dayIntelligence.report.met"
                    : "dayIntelligence.report.missed",
              )}
            </span>
          ) : null}
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => {
              set({ tag: g.tag, role: g.role, minimum: g.minimum, maximum: g.maximum });
              tag.current?.focus();
            }}
          >
            {t("dayIntelligence.report.edit")}
          </button>
          <button
            type="button"
            className="btn btn-secondary"
            disabled={pending}
            onClick={() => write({ action: "remove", tag: g.tag })}
          >
            {t("dayIntelligence.report.remove")}
          </button>
        </div>
      ))}
      <form
        className="report-goals"
        onSubmit={(e) => {
          e.preventDefault();
          if (draft.tag.trim() && !invalid)
            write({ action: "save", goal: { ...draft, tag: draft.tag.trim() } });
        }}
      >
        <label>
          {t("dayIntelligence.report.tag")}
          <input
            required
            ref={tag}
            list="day-tags"
            value={draft.tag}
            maxLength={80}
            onChange={(e) => set({ ...draft, tag: e.target.value })}
          />
        </label>
        <datalist id="day-tags">
          {trends.tags.map((text) => (
            <option key={text} value={text} />
          ))}
        </datalist>
        <label>
          {t("dayIntelligence.report.role")}
          <select
            value={draft.role}
            onChange={(e) => set({ ...draft, role: e.target.value as Goal["role"] })}
          >
            {roles.map((id) => (
              <option key={id} value={id}>
                {role(id)}
              </option>
            ))}
          </select>
        </label>
        {(["minimum", "maximum"] as const).map((k) => (
          <label key={k}>
            {t(`dayIntelligence.report.${k}`)}
            <input
              type="number"
              min={0}
              max={1500}
              value={draft[k] ?? ""}
              onChange={(e) =>
                set({ ...draft, [k]: e.target.value === "" ? null : Number(e.target.value) })
              }
            />
          </label>
        ))}
        <button
          type="submit"
          className="btn btn-primary"
          disabled={!draft.tag.trim() || invalid || pending}
        >
          {t("dayIntelligence.report.save")}
        </button>
      </form>
      {invalid ? <p role="alert">{t("dayIntelligence.report.invalid")}</p> : null}
      <p>{t("dayIntelligence.report.goalHelp")}</p>
      <h4>{t("dayIntelligence.report.blocks")}</h4>
      {trends.available ? (
        <>
          <strong>
            {t("dayIntelligence.report.focusTime", {
              total: duration(trends.focusMs),
              longest: duration(trends.longestMs),
            })}
          </strong>
          <p>{switches(trends)}</p>
        </>
      ) : null}
      <p>{t("dayIntelligence.report.focusHelp")}</p>
      {trends.blocks.length === 0 ? <p>{t("dayIntelligence.report.noBlocks")}</p> : null}
      {trends.blocks.map((b) => (
        <div className="report-line" key={b.startMs}>
          <strong>
            {b.objective} · {duration(b.durationMs)}
          </strong>
          <span>{clock(b)}</span>
          {b.interruptionMs > 0 ? (
            <span>
              {t("dayIntelligence.report.excluded", { duration: duration(b.interruptionMs) })}
            </span>
          ) : null}
          <span>{b.origins.map((o) => t(`activity.edit.origin.${o}`)).join(", ")}</span>
        </div>
      ))}
      {trends.available ? (
        <details onToggle={(e) => expand(e.currentTarget.open)}>
          <summary>{t("dayIntelligence.report.map")}</summary>
          {expanded &&
            trends.hours.map((h) => (
              <div className="report-line" key={h.startMs}>
                <strong>{clock(h)}</strong>
                {h.coveredMs ||
                h.focusMs ||
                h.appSwitches ||
                h.objectiveSwitches ||
                h.interruptions ||
                h.returns ? (
                  <>
                    <meter
                      min={0}
                      max={h.endMs - h.startMs}
                      value={h.focusMs}
                      aria-label={clock(h)}
                    />
                    <span>{duration(h.focusMs)}</span>
                    <span>{switches(h)}</span>
                    {h.coveredMs < h.endMs - h.startMs ? (
                      <span>{t("dayIntelligence.report.partial")}</span>
                    ) : null}
                  </>
                ) : (
                  <span>{t("dayIntelligence.report.uncovered")}</span>
                )}
              </div>
            ))}
        </details>
      ) : null}
    </div>
  );
}

function PeriodPicker({
  period,
  pending,
  change,
}: {
  period: ReportPeriod;
  pending: boolean;
  change: (p: ReportPeriod) => void;
}) {
  const t = useT();
  return (
    <label className="report-period">
      {t("dayIntelligence.report.period")}
      <select
        disabled={pending}
        value={period}
        onChange={(e) => change(e.target.value as ReportPeriod)}
      >
        {periods.map((p) => (
          <option key={p} value={p}>
            {t(`dayIntelligence.report.${p}`)}
          </option>
        ))}
      </select>
    </label>
  );
}

function History({ rows }: { rows: ProjectHistory[] }) {
  const t = useT();
  const locale = useLocale();
  const { date, duration, clock } = useFormats();
  if (!rows.length) return null;
  return (
    <section className="report-content" aria-label={t("dayIntelligence.report.history")}>
      <h3>{t("dayIntelligence.report.history")}</h3>
      {rows.map((row) => (
        <details key={row.project} className="report-period-row">
          <summary>
            {row.name ?? t("dayIntelligence.report.minimized")} ·{" "}
            {row.delivery === "confirmed"
              ? t("dayIntelligence.report.fact.delivered")
              : t("dayIntelligence.report.noDelivery")}
          </summary>
          <p>
            {t("dayIntelligence.report.human", { time: duration(row.humanMs) })} ·{" "}
            {row.executionMs == null
              ? t("dayIntelligence.report.noExecution")
              : t("dayIntelligence.report.execution", { time: duration(row.executionMs) })}
          </p>
          <ol>
            {row.facts.map((f) => (
              <li key={f.reference}>
                {date(f.startMs)} ·{" "}
                {f.endMs - f.startMs > 1
                  ? clock(f)
                  : formatTime(new Date(f.startMs).toISOString(), locale)}{" "}
                · {t(`dayIntelligence.report.fact.${f.kind}`)} ·{" "}
                {t(
                  f.certainty === "unavailable"
                    ? "dayIntelligence.report.unknown"
                    : `dayIntelligence.report.${f.certainty}`,
                )}
                {f.originExpired ? <span> · {t("dayIntelligence.report.expiry")}</span> : null}
              </li>
            ))}
          </ol>
        </details>
      ))}
    </section>
  );
}

function Compare({
  data,
  period,
  pending,
  change,
}: {
  data: DayInsights;
  period: ReportPeriod;
  pending: boolean;
  change: (p: ReportPeriod) => void;
}) {
  const t = useT();
  const { duration, date } = useFormats();
  return (
    <div className="report-content">
      <PeriodPicker period={period} pending={pending} change={change} />
      {period === "month" && data.monthly ? (
        <p>
          {t("dayIntelligence.report.monthTotal", { time: duration(data.monthly.foregroundMs) })}{" "}
          {data.monthly.originExpired ? t("dayIntelligence.report.expiry") : null}
        </p>
      ) : null}
      {data.comparison.unequal ? (
        <p className="report-warning">{t("dayIntelligence.report.unequal")}</p>
      ) : null}
      {(["current", "previous"] as const).map((k) => {
        const w = data.comparison[k],
          m = w.measurement,
          c = m.coverage;
        return (
          <div key={k} className="report-period-row">
            <h4>
              {t(`dayIntelligence.report.${k}`)} · {date(w.startMs)} - {date(w.endMs - 1)}
            </h4>
            <Coverage measurement={m} />
            <p>
              {t("dayIntelligence.report.recorded", {
                recorded: c.recordedDays,
                partial: c.partialDays,
                expired: duration(c.expiredMs),
              })}
            </p>
            <p>
              {m.foregroundMs || c.basicMs
                ? t("dayIntelligence.report.periodTime", {
                    foreground: duration(m.foregroundMs),
                    human: duration(m.interactionMs),
                    focus: duration(w.focusMs),
                  })
                : t("dayIntelligence.report.none")}
            </p>
          </div>
        );
      })}
    </div>
  );
}

function Calendar({ day }: { day: string }) {
  const t = useT();
  const { duration, clock } = useFormats();
  const [agenda, set] = useState<DayCalendar>();
  const [choice, select] = useState<CalendarChoice>();
  const [busy, setBusy] = useState(false);
  const serial = useRef(0);
  const load = async (source: CalendarChoice) => {
    const request = ++serial.current;
    select(source);
    set(undefined);
    setBusy(true);
    try {
      const response = await compareCalendar(day, source);
      if (request === serial.current) set(response);
    } catch {
      if (request === serial.current)
        set({ state: "error", events: [], accounts: [], observedMs: 0, plannedMs: 0 });
    } finally {
      if (request === serial.current) setBusy(false);
    }
  };
  useEffect(() => {
    // Never leave a title visible when returning from connector settings.
    const clear = () => {
      serial.current++;
      set(undefined);
      setBusy(false);
      select(undefined);
    };
    window.addEventListener("blur", clear);
    return () => window.removeEventListener("blur", clear);
  }, []);
  return (
    <div className="report-content">
      <h4>{t("dayIntelligence.report.calendar")}</h4>
      <p>{t("dayIntelligence.report.calendarHelp")}</p>
      <div className="report-line">
        <button
          type="button"
          className="btn btn-secondary"
          disabled={busy}
          onClick={() => void load({ source: "accounts" })}
        >
          {t("dayIntelligence.report.google")}
        </button>
        <button
          type="button"
          className="btn btn-secondary"
          disabled={busy}
          onClick={() => void load({ source: "local" })}
        >
          {t("dayIntelligence.report.local")}
        </button>
        {choice && choice.source !== "disconnect" ? (
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void load({ source: "disconnect" })}
          >
            {t("dayIntelligence.report.disconnect")}
          </button>
        ) : null}
      </div>
      {busy ? <p role="status">{t("dayIntelligence.report.loading")}</p> : null}
      {agenda && agenda.state !== "ready" ? (
        <p role="status">
          {t(
            agenda.state === "disconnected" && choice?.source === "accounts"
              ? "dayIntelligence.report.noAccounts"
              : `dayIntelligence.report.${agenda.state}`,
          )}
        </p>
      ) : null}
      {agenda?.accounts.map((account) => (
        <button
          key={account}
          type="button"
          className="btn btn-secondary"
          onClick={() => void load({ source: "google", account })}
        >
          {account}
        </button>
      ))}
      {agenda?.state === "ready" && choice?.source !== "accounts" ? (
        <>
          <strong>
            {t("dayIntelligence.report.calendarTime", {
              planned: duration(agenda.plannedMs),
              observed: duration(agenda.observedMs),
            })}
          </strong>
          <p>
            {t("dayIntelligence.report.source")} ·{" "}
            {choice?.source === "google"
              ? `Google · ${choice.account}`
              : t("dayIntelligence.report.system")}{" "}
            · {Intl.DateTimeFormat().resolvedOptions().timeZone}
          </p>
          {!agenda.events.length ? <p>{t("dayIntelligence.report.emptyCalendar")}</p> : null}
          {agenda.events.map((e) => (
            <details key={e.reference}>
              <summary>
                <strong>{e.title || t("dayIntelligence.report.untitled")}</strong> · {clock(e)} ·{" "}
                {t("dayIntelligence.report.planned")}
                {e.partial ? ` · ${t("dayIntelligence.report.partial")}` : ""}
              </summary>
              <p>
                {t("dayIntelligence.report.human", { time: duration(e.observedMs) })} ·{" "}
                {t("dayIntelligence.report.recording", { time: duration(e.meetingMs) })}
                {e.conflict ? ` · ${t("dayIntelligence.report.conflict")}` : ""}
              </p>
            </details>
          ))}
        </>
      ) : null}
    </div>
  );
}

function Review({
  stats,
  write,
  inspect,
  revision,
  pending,
}: {
  stats: DayInsights["calibration"];
  write: Write;
  inspect?: Inspect;
  revision: number;
  pending: boolean;
}) {
  const t = useT();
  const { clock, ratio } = useFormats();
  const [index, setIndex] = useState(0);
  const total = stats.samples.length;
  const sample = stats.samples[Math.min(index, total - 1)];
  return (
    <div className="report-content">
      <h4>{t("dayIntelligence.report.review")}</h4>
      <strong>
        {stats.evaluated
          ? t("dayIntelligence.report.agreement", { hits: stats.correct, total: stats.evaluated })
          : t("dayIntelligence.report.noReview")}
      </strong>
      <p aria-live="polite">
        {t("dayIntelligence.report.unreviewed", {
          pending: stats.pending,
          abstained: stats.abstained,
          corrected: stats.corrected,
        })}
      </p>
      {total ? (
        <p>
          {t("dayIntelligence.report.unclassified", {
            unknown: stats.unclassified,
            total,
            ratio: ratio(stats.unclassified / total),
          })}
        </p>
      ) : null}
      <p>
        {stats.paired
          ? t("dayIntelligence.report.paired", {
              before: stats.previousCorrect,
              total: stats.paired,
              after: stats.pairedCorrect,
            })
          : t("dayIntelligence.report.noPair")}
      </p>
      {sample ? (
        <>
          <p>{t("dayIntelligence.report.sampleHelp")}</p>
          <div className="report-line">
            <button
              type="button"
              className="btn btn-secondary"
              disabled={index <= 0 || pending}
              onClick={() => setIndex(index - 1)}
            >
              {t("dayIntelligence.report.back")}
            </button>
            <span>{t("dayIntelligence.report.position", { index: index + 1, total })}</span>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={index >= total - 1 || pending}
              onClick={() => setIndex(index + 1)}
            >
              {t("dayIntelligence.report.next")}
            </button>
          </div>
          <p>
            <strong>
              {sample.objective ?? t("dayIntelligence.report.unassigned")} · {clock(sample)}
            </strong>{" "}
            · {t(`activity.edit.origin.${sample.origin}`)} ·{" "}
            {t("dayIntelligence.report.version", { number: sample.revision })}
          </p>
          <div className="report-line">
            <span role="status">
              {t(`dayIntelligence.report.${sample.decision}`)}
              {sample.corrected ? ` · ${t("dayIntelligence.report.corrected")}` : ""}
            </span>
            {inspect ? (
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => inspect(sample.sessionId)}
              >
                {t("dayIntelligence.report.inspect")}
              </button>
            ) : null}
          </div>
          {sample.decision === "pending" ? (
            <form
              className="report-line"
              key={sample.reference}
              onSubmit={(e) => {
                e.preventDefault();
                const expected = String(new FormData(e.currentTarget).get("expected") ?? "").trim();
                if (expected)
                  write({ action: "review", expected, revision, reference: sample.reference });
              }}
            >
              <label>
                {t("dayIntelligence.report.expected")}
                <input
                  name="expected"
                  required
                  maxLength={256}
                  defaultValue={sample.objective ?? ""}
                />
              </label>
              <button type="submit" className="btn btn-primary" disabled={pending}>
                {t("dayIntelligence.report.confirm")}
              </button>
              <button
                type="button"
                className="btn btn-secondary"
                disabled={pending}
                onClick={() =>
                  write({ action: "review", expected: null, revision, reference: sample.reference })
                }
              >
                {t("dayIntelligence.report.abstain")}
              </button>
            </form>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
