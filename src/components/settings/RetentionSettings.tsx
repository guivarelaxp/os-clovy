import { useEffect, useRef, useState, type ReactNode } from "react";
import { useLocale, useT } from "../../i18n";
import {
  activityRetentionPreview,
  activitySaveSettings,
  type ActivitySettingsDto,
  type ActivityStatusDto,
  type RetentionPeriod,
} from "../../lib/activity-capture";
import { dictationRetention, type DictationWindow } from "../../lib/tauri";
import { ConfirmDialog } from "../ui/ConfirmDialog";

type Preview = { affected: number; token: string; reduced?: boolean };
type Pending = { review: Preview; commit: () => Promise<void> };

function useRetentionReview() {
  const t = useT();
  const [pending, setPending] = useState<Pending>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const focus = useRef<HTMLElement | null>(null);
  const close = () => setPending(undefined);
  // Restore after React has enabled the control and removed the dialog.
  // WebKit may suspend animation frames while the window is not visible.
  useEffect(() => {
    if (busy || pending) return;
    focus.current?.focus();
    focus.current = null;
  }, [busy, pending]);
  async function run(change: () => Promise<void>) {
    if (busy) return;
    setError(false);
    setBusy(true);
    try {
      await change();
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }
  async function select(
    target: HTMLElement,
    preview: () => Promise<Preview>,
    save: (token: string) => Promise<void>,
    shorter: boolean,
  ) {
    focus.current = target;
    await run(async () => {
      const review = await preview();
      const commit = () => save(review.token);
      if (review.reduced ?? shorter) setPending({ review, commit });
      else {
        if (target instanceof HTMLInputElement) focus.current = null;
        await commit();
      }
    });
  }
  return {
    select,
    busy: busy || !!pending,
    feedback: (
      <>
        {error && (
          <p className="settings-row-description" role="alert">
            {t("activity.retention.error")}
          </p>
        )}
        <ConfirmDialog
          className="retention-dialog"
          open={!!pending}
          onClose={close}
          onConfirm={async () => {
            if (pending) await run(pending.commit);
          }}
          destructive
          title={t("activity.retention.review")}
          confirmLabel={t("activity.retention.confirm")}
          description={
            <span className="retention-impact">
              {pending?.review.affected === 1
                ? t("activity.retention.single")
                : t("activity.retention.impact", { count: pending?.review.affected ?? 0 })}
            </span>
          }
        />
      </>
    ),
  };
}

function Row({ title, hint, children }: { title: string; hint: string; children: ReactNode }) {
  return (
    <div className="settings-row retention-row">
      <div className="settings-row-info">
        <h3 className="settings-row-title">{title}</h3>
        <p className="settings-row-description">{hint}</p>
      </div>
      <div className="settings-row-control">{children}</div>
    </div>
  );
}
function PeriodSelect({
  label,
  value,
  options,
  disabled,
  change,
}: {
  label: string;
  value: RetentionPeriod;
  options: RetentionPeriod[];
  disabled: boolean;
  change: (target: HTMLSelectElement, next: RetentionPeriod) => void;
}) {
  const t = useT();
  return (
    <select
      aria-label={label}
      className="dialog-input"
      value={value}
      disabled={disabled}
      onChange={(e) => {
        const target = e.currentTarget;
        const next = options.find((option) => String(option) === target.value);
        if (next !== undefined) change(target, next);
      }}
    >
      {options.map((option) => (
        <option key={option} value={option}>
          {typeof option === "number"
            ? t("activity.retention.duration", { count: option })
            : t(`activity.retention.${option}`)}
        </option>
      ))}
    </select>
  );
}
const fields = [
  "structuredRetention",
  "dailyRetention",
  "monthlyRetention",
  "projectRetention",
] as const;

export function ActivityRetention({
  settings,
  saving,
  saved,
}: {
  settings: ActivitySettingsDto;
  saving: boolean;
  saved: (s: ActivityStatusDto) => void;
}) {
  const t = useT();
  const { select, busy, feedback } = useRetentionReview();
  const [raw, setRaw] = useState(String(settings.retentionDays));
  useEffect(() => setRaw(String(settings.retentionDays)), [settings.retentionDays]);
  const change = async (target: HTMLElement, next: ActivitySettingsDto) => {
    await select(
      target,
      () => activityRetentionPreview(next),
      async (token) => saved(await activitySaveSettings(next, token)),
      true,
    );
  };
  const rawLabel = t("activity.retention.days");
  const submit = (target: HTMLInputElement) => {
    const days = Number(raw);
    setRaw(String(settings.retentionDays));
    if (!Number.isInteger(days) || days < 1 || days > 365 || days === settings.retentionDays)
      return;
    void change(target, { ...settings, retentionDays: days });
  };
  return (
    <section className="settings-group" aria-labelledby="activity-retention-heading">
      <h2 id="activity-retention-heading" className="settings-group-heading">
        {t("activity.retention.title")}
      </h2>
      <p className="settings-group-description retention-copy">{t("activity.retention.explain")}</p>
      <div className="settings-card">
        <div className="settings-rows">
          <Row title={t("activity.retention.raw")} hint={t("activity.retention.daysDescription")}>
            <input
              type="number"
              min={1}
              max={365}
              className="dialog-input"
              aria-label={rawLabel}
              value={raw}
              disabled={busy || saving}
              onChange={(e) => setRaw(e.target.value)}
              onBlur={(e) => submit(e.currentTarget)}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                if (e.key === "Escape") setRaw(String(settings.retentionDays));
              }}
            />
          </Row>
          {fields.map((field) => {
            const value = settings[field] ?? settings.retentionDays;
            const options: RetentionPeriod[] = [
              ...new Set([7, 30, 90, 365, ...(typeof value === "number" ? [value] : [])]),
            ].sort((a, b) => a - b);
            options.push("months12");
            if (field !== "structuredRetention") options.push("months24");
            if (field === "monthlyRetention" || field === "projectRetention")
              options.push("untilDeleted");
            const label = t(`activity.retention.${field}`);
            return (
              <Row key={field} title={label} hint={t(`activity.retention.${field}Hint`)}>
                <PeriodSelect
                  label={label}
                  value={value}
                  options={options}
                  disabled={busy || saving}
                  change={(target, next) => void change(target, { ...settings, [field]: next })}
                />
              </Row>
            );
          })}
        </div>
      </div>
      {feedback}
    </section>
  );
}

export function DictationRetention() {
  const t = useT(),
    locale = useLocale();
  const { select, busy, feedback } = useRetentionReview();
  const [period, setPeriod] = useState<DictationWindow>();
  const [error, setError] = useState(false);
  useEffect(() => {
    let current = true;
    void dictationRetention()
      .then((window) => {
        if (current) setPeriod(window);
      })
      .catch(() => {
        if (current) setError(true);
      });
    return () => {
      current = false;
    };
  }, []);
  const label = t("activity.retention.dictation");
  return (
    <>
      <Row
        title={label}
        hint={
          period
            ? t("activity.retention.dictationHint", {
                date: new Intl.DateTimeFormat(locale, {
                  dateStyle: "medium",
                  timeStyle: "short",
                }).format(new Date(period.availableFrom)),
              })
            : t(error ? "activity.retention.error" : "activity.retention.loading")
        }
      >
        {period && (
          <PeriodSelect
            label={label}
            value={period.retentionDays}
            options={[7, 30, 90]}
            disabled={busy}
            change={(target, next) => {
              const days = Number(next);
              void select(
                target,
                () => dictationRetention(days),
                async (token) => setPeriod(await dictationRetention(days, token)),
                days < period.retentionDays,
              );
            }}
          />
        )}
      </Row>
      {feedback}
    </>
  );
}
