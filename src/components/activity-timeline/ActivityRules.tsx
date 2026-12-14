import { useRef, useState, useLayoutEffect } from "react";
import { useLocale, useT } from "../../i18n";
import {
  editActivity,
  type ActivityChange,
  type ActivityEdit,
  type Attribution,
  type EditPreview,
  type Objectives,
  type TimelineSessionDetailDto,
  type TimelineSessionDto,
} from "../../lib/activity-timeline";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { CATEGORY_LABEL_KEYS, formatDuration, formatTime } from "./timeline-utils";

export function objectiveLabel(
  a: Attribution,
  session: TimelineSessionDto | undefined,
  t: ReturnType<typeof useT>,
) {
  if (a.pending) return t("activity.edit.pending");
  if (
    a.origin === "local" &&
    session &&
    a.objective === session.category.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)
  ) {
    return t(CATEGORY_LABEL_KEYS[session.category]);
  }
  return a.objective ?? t("activity.edit.noObjective");
}

export type EditorProps = {
  data: Objectives;
  from: number;
  to: number;
  reload: () => Promise<void>;
};
function localInput(ms: number) {
  const date = new Date(ms);
  return new Date(ms - date.getTimezoneOffset() * 60000).toISOString().slice(0, -1);
}
function parseInput(input: string, initial: number) {
  return input === localInput(initial) ? initial : Date.parse(input);
}
export function ActivityRules({
  session,
  detail,
  editor,
}: {
  session: TimelineSessionDto;
  detail: TimelineSessionDetailDto;
  editor: EditorProps;
}) {
  const { data, from, to, reload } = editor;
  const t = useT();
  const locale = useLocale();
  const [open, setOpen] = useState(false);
  const [erase, setErase] = useState<number>();
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);
  const [kind, setKind] = useState<ActivityEdit["kind"]>("correction");
  const [field, setField] = useState<ActivityEdit["field"]>("app");
  const [pattern, setPattern] = useState(session.appName);
  const [future, setFuture] = useState(false);
  const [tags, setTags] = useState("");
  const [objective, setObjective] = useState("");
  const [priority, setPriority] = useState(1);
  const [preview, setPreview] = useState<{
    result: EditPreview;
    edit: ActivityEdit;
    revision: number;
  } | null>(null);
  const first = Date.parse(session.startedAt);
  const last = Date.parse(session.endedAt);
  const [start, setStart] = useState(localInput(first));
  const [end, setEnd] = useState(localInput(last));
  const [split, setSplit] = useState(localInput(Math.floor((first + last) / 2)));
  const button = useRef<HTMLButtonElement>(null);
  const saveButton = useRef<HTMLButtonElement>(null);
  const pieces = data.pieces.filter((p) => p.sessionId === session.id);
  const rule = kind === "rule";
  const current = preview?.revision === data.revision ? preview : null;
  const focusOnDone = useRef(false);
  useLayoutEffect(() => {
    if (!busy && focusOnDone.current) {
      focusOnDone.current = false;
      const target = (current ? saveButton : button).current;
      target?.focus();
      target?.scrollIntoView?.({ block: "nearest" });
    }
  }, [current, busy]);
  const time = (ms: number) => formatTime(new Date(ms).toISOString(), locale);
  const selectField = (key: ActivityEdit["field"]) => {
    setField(key);
    setPattern(
      key === "app"
        ? session.appName
        : key === "title"
          ? (session.windowTitle ?? "")
          : key === "url"
            ? (detail.windows.find((w) => w.browserUrl)?.browserUrl ?? "")
            : "",
    );
  };
  const run = async (action: "preview" | "apply" | "undo" | "erase") => {
    if (busy) return;
    setBusy(true);
    setError(false);
    try {
      if (action === "preview") {
        let cleanPattern = rule ? pattern : "";
        if (rule && field === "url") {
          const url = new URL(pattern);
          if (!["http:", "https:"].includes(url.protocol)) throw new Error();
          url.username = "";
          url.password = "";
          url.hash = "";
          url.search = "";
          cleanPattern = url.href;
          setPattern(cleanPattern);
        }
        const edit: ActivityEdit = {
          kind,
          fromMs: parseInput(start, first),
          toMs: parseInput(end, last),
          objective: objective.trim(),
          tags: Array.from(
            new Set(
              tags
                .split(",")
                .map((v) => v.trim())
                .filter(Boolean),
            ),
          ),
          field,
          pattern: cleanPattern,
          priority,
          future: rule && future,
          splitMs: kind === "split" ? Date.parse(split) : undefined,
        };
        const result = await editActivity(data.revision, { action, edit });
        if (!result?.token) throw new Error();
        setPreview({ result, edit, revision: data.revision });
        focusOnDone.current = true;
      } else {
        if (action === "erase") {
          if (erase !== data.revision) throw Error();
          await editActivity(erase, { action, fromMs: first, toMs: last });
        } else if (action === "undo") await editActivity(data.revision, { action });
        else if (current)
          await editActivity(data.revision, {
            action,
            edit: current.edit,
            token: current.result.token,
          });
        await reload();
        setOpen(false);
        setPreview(null);
        focusOnDone.current = true;
      }
    } catch {
      setError(true);
      setPreview(null);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="activity-edits" aria-label={t("activity.edit.attribution")}>
      {pieces.map(({ attribution: a, startMs, endMs }) => (
        <div key={startMs} className="activity-evidence">
          <span>
            {[objectiveLabel(a, session, t), ...a.tags.filter((tag) => tag !== a.objective)].join(
              " · ",
            )}
          </span>
          <span>
            {time(startMs)} - {time(endMs)} · {t(`activity.edit.origin.${a.origin}`)} ·{" "}
            {t(`activity.edit.${a.confidence}`)}
          </span>
          {a.references.length > 0 ? (
            <details>
              <summary>{t("activity.edit.references")}</summary>
              {a.references.map((r) => (
                <code key={r}>{r}</code>
              ))}
            </details>
          ) : null}
        </div>
      ))}
      <div className="activity-actions">
        <button
          type="button"
          aria-expanded={open}
          ref={button}
          disabled={busy || !pieces.length}
          onClick={() => {
            setOpen(!open);
            setError(false);
            setPreview(null);
          }}
        >
          {t(open ? "activity.edit.cancel" : "activity.edit.edit")}
        </button>
        {!open && last > first ? (
          <button type="button" disabled={busy} onClick={() => setErase(data.revision)}>
            {t("activity.edit.erase")}
          </button>
        ) : null}
        <ConfirmDialog
          className="retention-dialog"
          open={erase !== undefined && erase === data.revision}
          destructive
          onClose={() => setErase(undefined)}
          onConfirm={() => run("erase")}
          title={t("activity.edit.eraseTitle")}
          confirmLabel={t("activity.edit.eraseConfirm")}
          description={
            <span className="retention-impact">
              {t("activity.edit.eraseEffect", {
                from: new Intl.DateTimeFormat(locale, {
                  dateStyle: "medium",
                  timeStyle: "medium",
                }).format(first),
                to: new Intl.DateTimeFormat(locale, {
                  dateStyle: "medium",
                  timeStyle: "medium",
                }).format(last),
              })}
            </span>
          }
        />
        {data.canUndo && !open ? (
          <button type="button" disabled={busy} onClick={() => void run("undo")}>
            {t("activity.edit.undo")}
          </button>
        ) : null}
      </div>
      {open ? (
        <form
          onChange={() => {
            setPreview(null);
            setError(false);
          }}
          onSubmit={(e) => {
            e.preventDefault();
            void run(current ? "apply" : "preview");
          }}
        >
          <fieldset disabled={busy}>
            <label>
              {t("activity.edit.action")}
              <select
                value={kind}
                onChange={(e) => {
                  const next = e.target.value as ActivityEdit["kind"];
                  setKind(next);
                  setStart(localInput(next === "rule" ? from : first));
                  setEnd(localInput(next === "rule" ? to : last));
                }}
              >
                {(["correction", "rule", "split", "merge"] as const).map((k) => (
                  <option key={k} value={k}>
                    {t(`activity.edit.${k}`)}
                  </option>
                ))}
              </select>
            </label>
            {kind !== "split" ? (
              <>
                <label>
                  {t("activity.edit.objective")}
                  <input
                    required
                    maxLength={120}
                    value={objective}
                    onChange={(e) => setObjective(e.target.value)}
                  />
                </label>
                <label>
                  {t("activity.edit.tags")}
                  <input
                    placeholder={t("activity.edit.commas")}
                    value={tags}
                    onChange={(e) => setTags(e.target.value)}
                  />
                </label>
              </>
            ) : null}
            {rule ? (
              <>
                <div className="activity-fields">
                  <label>
                    {t("activity.edit.by")}
                    <select
                      value={field}
                      onChange={(e) => selectField(e.target.value as ActivityEdit["field"])}
                    >
                      {(["app", "title", "path", "url"] as const).map((k) => (
                        <option key={k} value={k}>
                          {t(`activity.edit.${k}`)}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    {t("activity.edit.priority")}
                    <input
                      type="number"
                      required
                      value={priority}
                      onChange={(e) => setPriority(Number(e.target.value))}
                    />
                  </label>
                </div>
                <label>
                  {t("activity.edit.match")}
                  <input required value={pattern} onChange={(e) => setPattern(e.target.value)} />
                </label>
                <div className="activity-actions">
                  <label>
                    <input
                      type="checkbox"
                      checked={future}
                      onChange={(e) => setFuture(e.target.checked)}
                    />
                    {t("activity.edit.future")}
                  </label>
                  {pattern ? (
                    <button
                      type="button"
                      onClick={() => {
                        setPattern("");
                        setPreview(null);
                      }}
                    >
                      {t("activity.edit.dismiss")}
                    </button>
                  ) : null}
                </div>
                <p>{t("activity.edit.priorityHint")}</p>
              </>
            ) : null}
            {kind === "split" ? (
              <label>
                {t("activity.edit.at")}
                <input
                  type="datetime-local"
                  required
                  step="any"
                  value={split}
                  onChange={(e) => setSplit(e.target.value)}
                />
              </label>
            ) : rule && future ? (
              <p>{t("activity.edit.noPast")}</p>
            ) : (
              <>
                <label>
                  {t("activity.edit.from")}
                  <input
                    type="datetime-local"
                    required
                    step="any"
                    value={start}
                    onChange={(e) => setStart(e.target.value)}
                  />
                </label>
                <label>
                  {t("activity.edit.to")}
                  <input
                    type="datetime-local"
                    required
                    step="any"
                    value={end}
                    onChange={(e) => setEnd(e.target.value)}
                  />
                </label>
              </>
            )}
            {kind === "merge" ? <p>{t("activity.edit.mergeHint")}</p> : null}
            {current ? (
              <div className="activity-preview" role="status">
                <span>
                  {t("activity.edit.impact", {
                    records: t("activity.edit.recordCount", {
                      count: current.result.records.length,
                    }),
                    changes: t("activity.edit.changeCount", {
                      count: current.result.changed.length,
                    }),
                    conflicts: t("activity.edit.conflictCount", {
                      count: current.result.conflicts.length,
                    }),
                  })}
                </span>
                {!future || !rule ? (
                  <>
                    <span>
                      {time(current.result.fromMs)} - {time(current.result.toMs)} ·{" "}
                      {current.result.deltaMs >= 0 ? "+" : "-"}
                      {formatDuration(Math.abs(current.result.deltaMs), locale)}
                    </span>
                    <span>
                      {t("activity.edit.matches")} {current.result.records.join(", ")}
                    </span>
                    {current.result.conflicts.length ? (
                      <span>
                        {t("activity.edit.protected")} {current.result.conflicts.join(", ")}
                      </span>
                    ) : null}
                  </>
                ) : null}
              </div>
            ) : null}
            <button ref={saveButton} className="activity-commit" type="submit">
              {t(
                busy
                  ? "activity.edit.working"
                  : current
                    ? "activity.edit.save"
                    : "activity.edit.preview",
              )}
            </button>
          </fieldset>
        </form>
      ) : null}
      {error ? <p role="alert">{t("activity.edit.error")}</p> : null}
    </section>
  );
}

export function IntentControls({
  data,
  reload,
  documents,
  showUndo,
}: {
  data: Objectives;
  reload: () => Promise<void>;
  documents: boolean;
  showUndo: boolean;
}) {
  const t = useT();
  const locale = useLocale();
  const [open, setOpen] = useState(false);
  const [auto, setAuto] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const run = async (change: ActivityChange) => {
    if (busy) return;
    setBusy(true);
    setError(false);
    try {
      await editActivity(data.revision, change);
      await reload();
      setOpen(false);
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  };
  const intent = data.intent;
  const active = intent && intent.endedAt == null;
  return (
    <div className="activity-edits">
      {intent ? (
        <div className="activity-evidence" role="status">
          <span>
            {intent.label} · {t(`activity.edit.${intent.reason ?? "active"}`)}
          </span>
          <span>
            {new Date(intent.startedAt).toLocaleString(locale)}
            {intent.endedAt || intent.deadline
              ? ` - ${new Date(intent.endedAt ?? intent.deadline ?? 0).toLocaleString(locale)}`
              : ""}
          </span>
          {intent.reminder ? <span>{t("activity.edit.reminder")}</span> : null}
        </div>
      ) : null}
      <div className="activity-actions">
        {active ? (
          <button disabled={busy} type="button" onClick={() => void run({ action: "end" })}>
            {t("activity.edit.end")}
          </button>
        ) : (
          <button type="button" disabled={busy} aria-expanded={open} onClick={() => setOpen(!open)}>
            {t(open ? "activity.edit.cancel" : "activity.edit.new")}
          </button>
        )}
        {intent?.reason && intent.reason !== "manual" ? (
          <button type="button" disabled={busy} onClick={() => void run({ action: "recover" })}>
            {t("activity.edit.recover")}
          </button>
        ) : null}
        {data.canUndo && showUndo ? (
          <button disabled={busy} type="button" onClick={() => void run({ action: "undo" })}>
            {t("activity.edit.undo")}
          </button>
        ) : null}
      </div>
      {open && !active ? (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const values = new FormData(e.currentTarget);
            void run({
              action: "start",
              label: String(values.get("label")),
              minutes: Number(values.get("minutes")) || undefined,
              absentMinutes: auto ? Number(values.get("absent")) : undefined,
              sleepMinutes: auto ? Number(values.get("sleep")) : undefined,
            });
          }}
        >
          <fieldset disabled={busy}>
            <div className="activity-fields">
              <label>
                {t("activity.edit.label")}
                <input required name="label" maxLength={120} />
              </label>
              <label>
                {t("activity.edit.minutes")}
                <input
                  name="minutes"
                  type="number"
                  min={1}
                  placeholder={t("activity.edit.byHand")}
                />
              </label>
            </div>
            <label>
              <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
              {t("activity.edit.auto")}
            </label>
            {auto ? (
              <div className="activity-fields">
                <label>
                  {t("activity.edit.absentMinutes")}
                  <input name="absent" type="number" required min={1} defaultValue={120} />
                </label>
                <label>
                  {t("activity.edit.sleepMinutes")}
                  <input name="sleep" type="number" required min={1} defaultValue={30} />
                </label>
              </div>
            ) : null}
            <button className="activity-commit" type="submit">
              {t("activity.edit.start")}
            </button>
          </fieldset>
        </form>
      ) : null}
      <details>
        <summary>{t("activity.edit.sources")}</summary>
        <p>
          {t("activity.edit.unavailable")}{" "}
          {data.unavailable.map((s) => t(`activity.edit.source.${s}`)).join(", ")}
        </p>
        <p>{t(documents ? "activity.edit.folders" : "activity.edit.allowDocuments")}</p>
        <div className="activity-actions">
          {documents ? (
            <button
              disabled={busy}
              type="button"
              onClick={() => void run({ action: "allowFolder" })}
            >
              {t("activity.edit.folder")}
            </button>
          ) : null}
          {data.roots.map((r) => (
            <button
              disabled={busy}
              key={r.id}
              type="button"
              onClick={() => void run({ action: "forgetFolder", folderId: r.id })}
            >
              {t("activity.edit.forget")} {r.name}
            </button>
          ))}
        </div>
      </details>
      {error ? <p role="alert">{t("activity.edit.error")}</p> : null}
    </div>
  );
}
