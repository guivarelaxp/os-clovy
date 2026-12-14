import { useCallback, useEffect, useRef, useState } from "react";
import { useLocale, useT } from "../../i18n";
import {
  compareTrace,
  importTrace,
  traceBatches,
  undoTrace,
  type TraceBatch,
  type TracePreview,
  type TraceSelection,
} from "../../lib/activity-capture";

function initialSelection(csv: string): TraceSelection {
  const today = new Date();
  const local = (d: Date) =>
    new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  const from = `${local(today).slice(0, 10)}T00:00`;
  const tomorrow = new Date(today);
  tomorrow.setDate(today.getDate() + 1);
  return {
    csv,
    device: "",
    timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    from,
    to: `${local(tomorrow).slice(0, 10)}T00:00`,
  };
}

function readSelection(file: File) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = reject;
    reader.onabort = reject;
    reader.onload = () => {
      try {
        resolve(new TextDecoder("utf-8", { fatal: true }).decode(reader.result as ArrayBuffer));
      } catch {
        reject();
      }
    };
    reader.readAsArrayBuffer(file);
  });
}

export function TraceExchange({ enabled }: { enabled: boolean }) {
  const t = useT();
  const locale = useLocale();
  const format = new Intl.NumberFormat(locale, { maximumFractionDigits: 3 });
  const date = new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "short" });
  const [draft, setDraft] = useState<TraceSelection>();
  const [review, setReview] = useState<TracePreview>();
  const [history, setHistory] = useState<TraceBatch[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [notice, setNotice] = useState("");
  const choose = useRef<HTMLButtonElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const device = useRef<HTMLInputElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const restore = useRef(false);
  const generation = useRef(0);

  useEffect(() => {
    const current = ++generation.current;
    if (enabled)
      void traceBatches()
        .then((rows) => {
          if (current === generation.current) setHistory(rows ?? []);
        })
        .catch(() => {
          if (current === generation.current) setError(true);
        });
    return () => {
      generation.current++;
    };
  }, [enabled]);

  const reset = useCallback(() => {
    setDraft(undefined);
    setReview(undefined);
    setError(false);
    restore.current = true;
  }, []);
  const selecting = !!draft;
  useEffect(() => {
    if (busy) return;
    if (review) cancel.current?.focus();
    else if (selecting) device.current?.focus();
    else if (restore.current) {
      choose.current?.focus();
      restore.current = false;
    }
  }, [busy, review, selecting]);
  useEffect(() => {
    if (!selecting || busy) return;
    function cancelOnEscape(event: KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        reset();
      }
    }
    window.addEventListener("keydown", cancelOnEscape, true);
    return () => window.removeEventListener("keydown", cancelOnEscape, true);
  }, [selecting, busy, reset]);

  async function perform(action: () => Promise<void>) {
    if (busy) return;
    generation.current++;
    setBusy(true);
    setError(false);
    setNotice("");
    try {
      await action();
    } catch {
      setReview(undefined);
      setError(true);
      restore.current = true;
    } finally {
      setBusy(false);
    }
  }
  async function select(file: File) {
    if (!file.name.toLowerCase().endsWith(".csv") || !file.size || file.size > 8 * 1024 * 1024)
      throw Error();
    setDraft(initialSelection(await readSelection(file)));
  }
  async function save(selection: TraceSelection, preview: TracePreview) {
    const result = await importTrace(selection, preview.token);
    reset();
    setNotice(t("activity.trace.added", { seconds: format.format(result.addedSeconds) }));
    setHistory(await traceBatches());
  }
  async function undo(id: string) {
    await undoTrace(id);
    setHistory((rows) => rows.filter((row) => row.id !== id));
    reset();
    setNotice(t("activity.trace.removed"));
  }
  return (
    <section className="settings-group trace-exchange" aria-labelledby="trace-heading">
      <h2 id="trace-heading" className="settings-group-heading">
        {t("activity.trace.title")}
      </h2>
      <div className="settings-card" aria-busy={busy}>
        <div className="settings-rows">
          <div className="settings-row">
            <div className="settings-row-info">
              <h3 className="settings-row-title">{t("activity.trace.source")}</h3>
              <p className="settings-row-description">
                {t(enabled ? "activity.trace.hint" : "activity.trace.off")}
              </p>
            </div>
            <input
              ref={fileInput}
              type="file"
              hidden
              accept=".csv,text/csv"
              aria-label={t("activity.trace.file")}
              onChange={(e) => {
                const file = e.currentTarget.files?.[0];
                e.currentTarget.value = "";
                if (file) void perform(() => select(file));
              }}
            />
            <button
              type="button"
              hidden={!!draft}
              ref={choose}
              className="btn btn-secondary"
              disabled={!enabled || busy}
              onClick={() => fileInput.current?.click()}
            >
              {t("activity.trace.choose")}
            </button>
          </div>
          {draft && (
            <div className="trace-review settings-row">
              {review ? (
                <>
                  <p className="settings-row-description">
                    {draft.device} · {draft.timeZone}
                    <br />
                    {draft.from.replace("T", " ")} - {draft.to.replace("T", " ")}
                  </p>
                  <h3 className="settings-row-title">
                    {t("activity.trace.eligible", {
                      seconds: format.format(review.recoverableSeconds),
                    })}
                  </h3>
                  <p className="settings-row-description">{t("activity.trace.limit")}</p>
                  <p className="settings-row-description">
                    {t("activity.trace.counts", {
                      overlap: format.format(review.overlapSeconds),
                      duplicates: review.duplicates,
                      errors: review.errors,
                      denied: review.denied,
                    })}
                  </p>
                  {review.apps.length > 0 && (
                    <table>
                      <thead>
                        <tr>
                          <th>{t("activity.trace.app")}</th>
                          <th>{t("activity.trace.same")}</th>
                          <th>{t("activity.trace.different")}</th>
                        </tr>
                      </thead>
                      <tbody>
                        {review.apps.map((row) => (
                          <tr key={row.id}>
                            <th scope="row">{row.app}</th>
                            <td>{format.format(row.agreeSeconds)} s</td>
                            <td>{format.format(row.differSeconds)} s</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </>
              ) : (
                <>
                  <p className="settings-row-description">{t("activity.trace.check")}</p>
                  <div className="trace-fields">
                    {(["device", "timeZone", "from", "to"] as const).map((field) => (
                      <label key={field}>
                        {t(`activity.trace.${field}`)}
                        <input
                          ref={field === "device" ? device : undefined}
                          className="dialog-input"
                          autoComplete="off"
                          type={field === "from" || field === "to" ? "datetime-local" : "text"}
                          value={draft[field]}
                          disabled={busy}
                          onChange={(e) => setDraft({ ...draft, [field]: e.target.value })}
                        />
                      </label>
                    ))}
                  </div>
                </>
              )}
              <div className="trace-actions">
                <button
                  type="button"
                  ref={cancel}
                  className="btn btn-secondary"
                  disabled={busy}
                  onClick={reset}
                >
                  {t("activity.trace.cancel")}
                </button>
                {review ? (
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={busy || !review.recoverableSeconds}
                    onClick={() => void perform(() => save(draft, review))}
                  >
                    {t("activity.trace.confirm")}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={
                      busy ||
                      !draft.device.trim() ||
                      !draft.timeZone.trim() ||
                      !draft.from ||
                      !draft.to ||
                      draft.to <= draft.from
                    }
                    onClick={() => void perform(async () => setReview(await compareTrace(draft)))}
                  >
                    {t("activity.trace.compare")}
                  </button>
                )}
              </div>
            </div>
          )}
          {error && (
            <p className="settings-row-description trace-notice" role="alert">
              {t("activity.trace.error")}
            </p>
          )}
          {(busy || notice) && (
            <p className="settings-row-description trace-notice" role="status">
              {busy ? t("activity.trace.busy") : notice}
            </p>
          )}
          {!draft &&
            history.map((batch) => (
              <div className="settings-row" key={batch.id}>
                <div className="settings-row-info">
                  <h3 className="settings-row-title">
                    {t("activity.trace.batch", { seconds: format.format(batch.seconds) })}
                  </h3>
                  <p className="settings-row-description">
                    {date.format(batch.fromMs)} - {date.format(batch.toMs)}
                  </p>
                </div>
                <button
                  type="button"
                  className="btn btn-secondary"
                  disabled={busy}
                  aria-label={`${t("activity.trace.undo")} ${date.format(batch.fromMs)}`}
                  onClick={() => void perform(() => undo(batch.id))}
                >
                  {t("activity.trace.undo")}
                </button>
              </div>
            ))}
        </div>
      </div>
    </section>
  );
}
