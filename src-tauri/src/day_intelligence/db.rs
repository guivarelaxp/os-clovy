//! Day intelligence tables in the encrypted `activity.sqlite3` (migration 4,
//! `day_intelligence`): hour reports, workstreams and their hours, day
//! summaries, and the scheduler's run records. This is also the read API
//! other slices use (the MCP `get_day_summary` tool): `summary_of_day`,
//! `workstreams_of_day`, `hour_reports_of_day`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::query::query;
use sqlx::query_scalar::query_scalar;
use sqlx::row::Row;
use sqlx_sqlite::SqliteRow;

use super::hour::{ActivityPeriod, HourActivity};
use super::schedule::{next_attempt, RunOutcome, RunRecord};
use super::summary::{DaySummaryDto, HourReportDto, Insight, Standup, SummaryTrigger};
use super::workstreams::{FoldPlan, WorkstreamDto, WorkstreamHourDto};
use crate::activity::store::{timestamp, ActivityStore, StoreError};

/// A finished hour report to store.
#[derive(Clone, Debug, PartialEq)]
pub struct NewHourReport {
    pub hour: String,
    pub day: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub active_minutes: i64,
    pub summary: String,
    pub activities: Vec<HourActivity>,
    pub distilled: String,
    pub distill_stats: Value,
    pub locale: String,
    pub provider: String,
    pub generated_at: DateTime<Utc>,
}

const REPORT_COLUMNS: &str =
    "hour, started_at, ended_at, active_minutes, summary, activities_json, provider, generated_at";

fn report_dto(row: &SqliteRow) -> HourReportDto {
    HourReportDto {
        hour: row.get(0),
        started_at: row.get(1),
        ended_at: row.get(2),
        active_minutes: row.get(3),
        summary: row.get(4),
        activities: serde_json::from_str(row.get::<&str, _>(5)).unwrap_or_default(),
        provider: row.get(6),
        generated_at: row.get(7),
    }
}

pub async fn insert_hour_report(
    store: &ActivityStore,
    report: &NewHourReport,
) -> Result<(), StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    verify_revision(
        &mut tx,
        report.distill_stats.get("revision").and_then(Value::as_i64),
    )
    .await?;
    query(
        "INSERT INTO day_hour_reports (hour, day, started_at, ended_at, active_minutes, summary,
            activities_json, distilled, distill_json, locale, provider, generated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(hour) DO NOTHING",
    )
    .bind(&report.hour)
    .bind(&report.day)
    .bind(timestamp(report.started_at))
    .bind(timestamp(report.ended_at))
    .bind(report.active_minutes)
    .bind(&report.summary)
    .bind(serde_json::to_string(&report.activities).unwrap_or_else(|_| "[]".into()))
    .bind(&report.distilled)
    .bind(report.distill_stats.to_string())
    .bind(&report.locale)
    .bind(&report.provider)
    .bind(timestamp(report.generated_at))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn hour_report_exists(store: &ActivityStore, hour: &str) -> Result<bool, StoreError> {
    Ok(query("SELECT 1 FROM day_hour_reports WHERE hour = ?")
        .bind(hour)
        .fetch_optional(store.pool())
        .await?
        .is_some())
}

/// The day's hour reports, in hour order.
pub async fn hour_reports_of_day(
    store: &ActivityStore,
    day: &str,
) -> Result<Vec<HourReportDto>, StoreError> {
    hour_reports_through(store, day, i64::MAX).await
}

pub(crate) async fn hour_reports_through(
    store: &ActivityStore,
    day: &str,
    cut: i64,
) -> Result<Vec<HourReportDto>, StoreError> {
    Ok(query(&format!(
        "SELECT {REPORT_COLUMNS} FROM day_hour_reports WHERE day = ? AND rowid<=? ORDER BY hour"
    ))
    .bind(day)
    .bind(cut)
    .fetch_all(store.pool())
    .await?
    .iter()
    .map(report_dto)
    .collect())
}

/// Reports of `day` not folded into workstreams yet, in hour order.
pub async fn unfolded_reports(
    store: &ActivityStore,
    day: &str,
) -> Result<Vec<HourReportDto>, StoreError> {
    Ok(query(&format!(
        "SELECT {REPORT_COLUMNS} FROM day_hour_reports
         WHERE day = ? AND folded_at IS NULL ORDER BY hour"
    ))
    .bind(day)
    .fetch_all(store.pool())
    .await?
    .iter()
    .map(report_dto)
    .collect())
}

/// `day_workstream_hours.periods_json`: where an hour's work was located,
/// its seconds and located_seconds, and how many minutes that covers. NULL: only
/// the hour is known.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredLocation {
    #[serde(default)]
    pub seconds: Option<i64>,
    #[serde(default)]
    pub located_seconds: Option<i64>,
    #[serde(default)]
    pub located_minutes: Option<i64>,
    #[serde(default)]
    pub periods: Option<Vec<ActivityPeriod>>,
}

fn location_json(
    seconds: i64,
    located_seconds: i64,
    located_minutes: i64,
    periods: &Option<Vec<ActivityPeriod>>,
) -> Option<String> {
    serde_json::to_string(&StoredLocation {
        seconds: Some(seconds),
        located_seconds: Some(located_seconds),
        located_minutes: Some(located_minutes),
        periods: periods.clone(),
    })
    .ok()
}

/// The day's workstreams (oldest first) with their hours; seconds and minutes are the
/// sum of the hours' measured active times. An hour stored without periods (or
/// with an unreadable location) reads as `periods: None`, known by hour only.
pub async fn workstreams_of_day(
    store: &ActivityStore,
    day: &str,
) -> Result<Vec<WorkstreamDto>, StoreError> {
    workstreams_through(store, day, i64::MAX).await
}

pub(crate) async fn workstreams_through(
    store: &ActivityStore,
    day: &str,
    cut: i64,
) -> Result<Vec<WorkstreamDto>, StoreError> {
    let rows = query(
        "SELECT w.id, w.title, w.summary, h.hour, h.minutes, h.note, h.periods_json
         FROM day_workstreams w
         LEFT JOIN day_workstream_hours h ON h.workstream_id = w.id AND h.rowid<=?
         WHERE w.day = ? ORDER BY w.id, h.hour",
    )
    .bind(cut)
    .bind(day)
    .fetch_all(store.pool())
    .await?;
    let mut workstreams: Vec<WorkstreamDto> = Vec::new();
    for row in &rows {
        let id: i64 = row.get(0);
        if workstreams.last().map(|workstream| workstream.id) != Some(id) {
            workstreams.push(WorkstreamDto {
                id,
                title: row.get(1),
                summary: row.get(2),
                minutes: 0,
                seconds: 0,
                hours: Vec::new(),
            });
        }
        let (Some(hour), Some(workstream)) =
            (row.get::<Option<String>, _>(3), workstreams.last_mut())
        else {
            continue;
        };
        let location: Option<StoredLocation> = row
            .get::<Option<&str>, _>(6)
            .and_then(|json| serde_json::from_str(json).ok());
        let minutes: i64 = row.get(4);
        let seconds: i64 = location
            .as_ref()
            .and_then(|found| found.seconds)
            .unwrap_or(minutes * 60);
        let located_minutes: i64 = location
            .as_ref()
            .and_then(|found| found.located_minutes)
            .unwrap_or(0);
        let located_seconds: i64 = location
            .as_ref()
            .and_then(|found| found.located_seconds)
            .unwrap_or(located_minutes * 60);
        workstream.minutes += minutes;
        workstream.seconds += seconds;
        workstream.hours.push(WorkstreamHourDto {
            hour,
            minutes,
            seconds,
            note: row.get(5),
            located_minutes,
            located_seconds,
            periods: location.and_then(|found| found.periods),
        });
    }
    Ok(workstreams)
}

/// Applies an hour's fold in one transaction and marks the report folded.
/// Returns false (and writes nothing) when the hour was folded already.
pub async fn apply_fold(
    store: &ActivityStore,
    day: &str,
    hour: &str,
    plan: &FoldPlan,
    now: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let at = timestamp(now);
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    let marked =
        query("UPDATE day_hour_reports SET folded_at = ? WHERE hour = ? AND folded_at IS NULL")
            .bind(&at)
            .bind(hour)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if marked == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    for append in &plan.appends {
        let inserted = query(
            "INSERT INTO day_workstream_hours (workstream_id, hour, minutes, note, periods_json)
             SELECT id, ?, ?, ?, ? FROM day_workstreams WHERE id = ? AND day = ?
             ON CONFLICT(workstream_id, hour) DO NOTHING",
        )
        .bind(hour)
        .bind(append.minutes)
        .bind(&append.note)
        .bind(location_json(
            append.seconds,
            append.located_seconds,
            append.located_minutes,
            &append.periods,
        ))
        .bind(append.workstream_id)
        .bind(day)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 0 {
            continue;
        }
        query(
            "UPDATE day_workstreams
             SET summary = COALESCE(?, summary), last_hour = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(append.summary.as_deref())
        .bind(hour)
        .bind(&at)
        .bind(append.workstream_id)
        .execute(&mut *tx)
        .await?;
    }
    for create in &plan.creates {
        let id = query(
            "INSERT INTO day_workstreams (day, title, summary, first_hour, last_hour, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(day)
        .bind(&create.title)
        .bind(&create.summary)
        .bind(hour)
        .bind(hour)
        .bind(&at)
        .bind(&at)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        query(
            "INSERT INTO day_workstream_hours (workstream_id, hour, minutes, note, periods_json)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(hour)
        .bind(create.minutes)
        .bind(&create.note)
        .bind(location_json(
            create.seconds,
            create.located_seconds,
            create.located_minutes,
            &create.periods,
        ))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
pub async fn save_summary(
    store: &ActivityStore,
    summary: &DaySummaryDto,
) -> Result<(), StoreError> {
    save_scoped_summary(store, summary, None).await
}
#[cfg(test)]
pub(crate) async fn save_scoped_summary(
    store: &ActivityStore,
    summary: &DaySummaryDto,
    policy: Option<&str>,
) -> Result<(), StoreError> {
    save_current_summary(store, summary, policy, None).await
}
async fn verify_revision(
    conn: &mut sqlx_sqlite::SqliteConnection,
    expected: Option<i64>,
) -> Result<(), StoreError> {
    if let Some(expected) = expected {
        let revision: i64 = query_scalar("SELECT coalesce(max(id),0) FROM activity_revisions")
            .fetch_one(conn)
            .await?;
        if revision != expected {
            return Err(outdated());
        }
    }
    Ok(())
}

/// A model call runs outside the write transaction. Erasure or correction
/// while it was running invalidates its result, even after the old row is gone.
pub(super) async fn save_current_summary(
    store: &ActivityStore,
    summary: &DaySummaryDto,
    policy: Option<&str>,
    revision: Option<i64>,
) -> Result<(), StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    verify_revision(&mut tx, revision).await?;
    let standup = json!({
        "policy":policy,
        "done": summary.standup.done,
        "in_progress": summary.standup.in_progress,
        "blockers": summary.standup.blockers,
    });
    query(
        "INSERT INTO day_summaries (day, headline, narrative, insights_json, standup_json,
            hours_covered, locale, provider, trigger, generated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(day) DO UPDATE SET
            headline = excluded.headline, narrative = excluded.narrative,
            insights_json = excluded.insights_json, standup_json = excluded.standup_json,
            hours_covered = excluded.hours_covered, locale = excluded.locale,
            provider = excluded.provider, trigger = excluded.trigger,
            generated_at = excluded.generated_at",
    )
    .bind(&summary.day)
    .bind(&summary.headline)
    .bind(&summary.narrative)
    .bind(serde_json::to_string(&summary.insights).unwrap_or_else(|_| "[]".into()))
    .bind(standup.to_string())
    .bind(summary.hours_covered)
    .bind(&summary.locale)
    .bind(&summary.provider)
    .bind(summary.trigger.as_str())
    .bind(&summary.generated_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

fn string_list(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The stored summary of a local day ("YYYY-MM-DD").
pub async fn summary_of_day(
    store: &ActivityStore,
    day: &str,
) -> Result<Option<DaySummaryDto>, StoreError> {
    summary_through(store, day, i64::MAX).await
}

pub(crate) async fn summary_through(
    store: &ActivityStore,
    day: &str,
    cut: i64,
) -> Result<Option<DaySummaryDto>, StoreError> {
    let Some(row) = query(
        "SELECT day, headline, narrative, insights_json, standup_json, hours_covered, locale,
                provider, trigger, generated_at
         FROM day_summaries WHERE day = ? AND rowid<=?",
    )
    .bind(day)
    .bind(cut)
    .fetch_optional(store.pool())
    .await?
    else {
        return Ok(None);
    };
    let standup: Value = serde_json::from_str(row.get::<&str, _>(4)).unwrap_or(Value::Null);
    let insights: Vec<Insight> = serde_json::from_str(row.get::<&str, _>(3)).unwrap_or_default();
    Ok(Some(DaySummaryDto {
        day: row.get(0),
        headline: row.get(1),
        narrative: row.get(2),
        insights,
        standup: Standup {
            done: string_list(&standup, "done"),
            in_progress: string_list(&standup, "in_progress"),
            blockers: string_list(&standup, "blockers"),
        },
        hours_covered: row.get(5),
        locale: row.get(6),
        provider: row.get(7),
        trigger: SummaryTrigger::parse(row.get::<&str, _>(8)),
        generated_at: row.get(9),
    }))
}

pub async fn run_record(store: &ActivityStore, key: &str) -> Result<Option<RunRecord>, StoreError> {
    Ok(
        query("SELECT attempts, outcome, next_attempt_at FROM day_intelligence_runs WHERE key = ?")
            .bind(key)
            .fetch_optional(store.pool())
            .await?
            .map(|row| RunRecord {
                attempts: row.get(0),
                outcome: RunOutcome::parse(row.get::<&str, _>(1)),
                next_attempt_at: row
                    .get::<Option<&str>, _>(2)
                    .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                    .map(|at| at.with_timezone(&Utc)),
            }),
    )
}

/// Records an outcome; a failure counts an attempt and schedules the retry.
pub async fn record_run(
    store: &ActivityStore,
    key: &str,
    outcome: RunOutcome,
    error: Option<&str>,
    now: DateTime<Utc>,
) -> Result<RunRecord, StoreError> {
    let previous = run_record(store, key)
        .await?
        .map_or(0, |record| record.attempts);
    let attempts = previous + 1;
    let next = match outcome {
        RunOutcome::Failed => next_attempt(now, attempts),
        RunOutcome::Ok | RunOutcome::Empty => None,
    };
    query(
        "INSERT INTO day_intelligence_runs (key, attempts, outcome, last_error, next_attempt_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET attempts = excluded.attempts, outcome = excluded.outcome,
            last_error = excluded.last_error, next_attempt_at = excluded.next_attempt_at,
            updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(attempts)
    .bind(outcome.as_str())
    .bind(error)
    .bind(next.map(timestamp))
    .bind(timestamp(now))
    .execute(store.pool())
    .await?;
    Ok(RunRecord {
        attempts,
        outcome,
        next_attempt_at: next,
    })
}

/// Sends `day`'s text written in another language than `locale` back for
/// generation (see `pipeline::relocalize_day`). True when anything went.
pub async fn relocalize_day(
    store: &ActivityStore,
    day: &str,
    locale: &str,
) -> Result<bool, StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    let stale_reports: i64 =
        query_scalar("SELECT COUNT(*) FROM day_hour_reports WHERE day = ? AND locale <> ?")
            .bind(day)
            .bind(locale)
            .fetch_one(&mut *tx)
            .await?;
    let stale_summary: i64 =
        query_scalar("SELECT COUNT(*) FROM day_summaries WHERE day = ? AND locale <> ?")
            .bind(day)
            .bind(locale)
            .fetch_one(&mut *tx)
            .await?;
    if stale_reports == 0 && stale_summary == 0 {
        tx.commit().await?;
        return Ok(false);
    }
    let hour_keys = format!("{day}T%");
    if stale_reports > 0 {
        query("DELETE FROM day_hour_reports WHERE day = ? AND locale <> ?")
            .bind(day)
            .bind(locale)
            .execute(&mut *tx)
            .await?;
        // Workstream titles are in the old language too: the day folds again
        // from the reports that stay.
        query(
            "DELETE FROM day_workstream_hours WHERE workstream_id IN
                (SELECT id FROM day_workstreams WHERE day = ?)",
        )
        .bind(day)
        .execute(&mut *tx)
        .await?;
        query("DELETE FROM day_workstreams WHERE day = ?")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        query("UPDATE day_hour_reports SET folded_at = NULL WHERE day = ?")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        query(
            "DELETE FROM day_intelligence_runs
             WHERE key LIKE 'hour:' || ? OR key LIKE 'fold:' || ?",
        )
        .bind(&hour_keys)
        .bind(&hour_keys)
        .execute(&mut *tx)
        .await?;
    }
    // A summary in another language, or one written from the reports that
    // just went, is written again as soon as the reports are, with the
    // trigger it had (`pipeline::finish_pending_resummary`). The scheduled
    // run keeps its record, so it does not write a second one.
    let trigger: Option<String> = query_scalar("SELECT trigger FROM day_summaries WHERE day = ?")
        .bind(day)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(trigger) = trigger {
        query("DELETE FROM day_summaries WHERE day = ?")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        query("DELETE FROM day_intelligence_runs WHERE key LIKE 'resummary:' || ? || ':%'")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        query(
            "INSERT INTO day_intelligence_runs (key, attempts, outcome, last_error, next_attempt_at, updated_at)
             VALUES (?, 0, 'ok', NULL, NULL, ?)",
        )
        .bind(format!("resummary:{day}:{}", SummaryTrigger::parse(&trigger).as_str()))
        .bind(timestamp(Utc::now()))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// The summary of `day` waiting to be written again after a language
/// change, by the trigger it had.
pub async fn pending_resummary(
    store: &ActivityStore,
    day: &str,
) -> Result<Option<SummaryTrigger>, StoreError> {
    let key: Option<String> = query_scalar(
        "SELECT key FROM day_intelligence_runs WHERE key LIKE 'resummary:' || ? || ':%'",
    )
    .bind(day)
    .fetch_optional(store.pool())
    .await?;
    Ok(key.and_then(|key| key.rsplit(':').next().map(SummaryTrigger::parse)))
}

pub async fn clear_resummary(store: &ActivityStore, day: &str) -> Result<(), StoreError> {
    query("DELETE FROM day_intelligence_runs WHERE key LIKE 'resummary:' || ? || ':%'")
        .bind(day)
        .execute(store.pool())
        .await?;
    Ok(())
}

/// Retention: removes everything of days before `cutoff_day`.
pub async fn prune(store: &ActivityStore, cutoff_day: &str) -> Result<u64, StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    let mut removed = 0;
    for statement in [
        "DELETE FROM day_hour_reports WHERE day < ?",
        "DELETE FROM day_workstreams WHERE day < ?",
        "DELETE FROM day_summaries WHERE day < ?",
    ] {
        removed += query(statement)
            .bind(cutoff_day)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    }
    query("DELETE FROM activity_reviews WHERE day < ?")
        .bind(cutoff_day)
        .execute(&mut *tx)
        .await?;
    // Run keys end with the hour or day they are about.
    query(
        "DELETE FROM day_intelligence_runs
         WHERE substr(key, instr(key, ':') + 1, 10) < ?",
    )
    .bind(cutoff_day)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(removed)
}

/// One window segment of a session: when it was seen, its URL, its text.
pub type SessionDocument = (String, Option<String>, String);

/// Window segments (local text) seen in `[from, to)` of each of the
/// timeline sessions, in one query.
pub async fn session_documents(
    store: &ActivityStore,
    session_ids: &[i64],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<HashMap<i64, Vec<SessionDocument>>, StoreError> {
    let mut documents: HashMap<i64, Vec<SessionDocument>> = HashMap::new();
    if session_ids.is_empty() {
        return Ok(documents);
    }
    let rows = query(
        "SELECT s.id, ts.seen_at, ts.browser_url, ts.body
         FROM timeline_sessions s JOIN timeline_search ts
           ON ts.rowid BETWEEN s.search_rowid_first AND s.search_rowid_last
          AND ts.session_id = s.id
         WHERE s.id IN (SELECT value FROM json_each(?))
           AND ts.seen_at >= ? AND ts.seen_at < ? AND ts.body <> ''
         ORDER BY ts.rowid",
    )
    .bind(json!(session_ids).to_string())
    .bind(timestamp(from))
    .bind(timestamp(to))
    .fetch_all(store.pool())
    .await?;
    for row in &rows {
        let url: String = row.get(2);
        documents.entry(row.get(0)).or_default().push((
            row.get(1),
            (!url.is_empty()).then_some(url),
            row.get(3),
        ));
    }
    Ok(documents)
}

/// Always present on new hours, even if the provider omitted placements.
/// Only legacy hours still need a separate fold request after restart.
pub(super) async fn hour_placements(
    store: &ActivityStore,
    hour: &str,
) -> Result<Option<Vec<super::workstreams::Placement>>, StoreError> {
    let raw: Option<String> =
        query_scalar("SELECT distill_json FROM day_hour_reports WHERE hour=?")
            .bind(hour)
            .fetch_optional(store.pool())
            .await?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .as_ref()
        .and_then(super::workstreams::parse_placements))
}

use super::trends::Goal;
use crate::activity::{attribution::opaque, timeline::blocks::Objectives};

pub(super) fn outdated() -> StoreError {
    StoreError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "Invalid or outdated report",
    ))
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Update {
    Save {
        goal: Goal,
    },
    Remove {
        tag: String,
    },
    Review {
        reference: String,
        expected: Option<String>,
        revision: i64,
    },
}

pub(crate) async fn goals(store: &ActivityStore, profile: &str) -> Result<Vec<Goal>, StoreError> {
    let rows: Vec<String> =
        query_scalar("SELECT goal FROM activity_goals WHERE profile=? ORDER BY tag")
            .bind(profile)
            .fetch_all(store.pool())
            .await?;
    rows.into_iter()
        .map(|s| serde_json::from_str(&s).map_err(|_| outdated()))
        .collect()
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Calibration {
    correct: usize,
    evaluated: usize,
    abstained: usize,
    pending: usize,
    corrected: usize,
    unclassified: usize,
    paired: usize,
    paired_correct: usize,
    previous_correct: usize,
    samples: Vec<Sample>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    reference: String,
    session_id: i64,
    start_ms: i64,
    end_ms: i64,
    objective: Option<String>,
    origin: crate::activity::attribution::Origin,
    decision: &'static str,
    corrected: bool,
    revision: i64,
}

fn references<'a>(
    profile: &str,
    o: &'a Objectives,
) -> impl Iterator<Item = (String, usize, &'a crate::activity::timeline::blocks::Piece)> {
    let mut rows: Vec<_> = o
        .pieces
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let id = opaque(
                profile,
                &format!("{}:{}:{}", p.session_id, p.start_ms, p.end_ms),
            );
            (id, index, p)
        })
        .collect();
    // A bounded, reproducible sample independent of the predicted objective.
    rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    rows.truncate(25);
    rows.sort_by_key(|r| r.2.start_ms);
    rows.into_iter()
}
pub(super) async fn update(
    store: &ActivityStore,
    profile: &str,
    day: &str,
    o: &Objectives,
    change: Update,
    authorized: impl Fn() -> bool,
) -> Result<(), StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    if !authorized() {
        return Err(outdated());
    }
    match change {
        Update::Save { goal } if goal.valid() => {
            query("INSERT INTO activity_goals(profile,tag,goal) VALUES(?,?,?) ON CONFLICT(profile,tag) DO UPDATE SET goal=excluded.goal")
            .bind(profile).bind(&goal.tag).bind(serde_json::to_string(&goal).map_err(|_|outdated())?).execute(&mut *tx).await?;
        }
        Update::Remove { tag } => {
            query("DELETE FROM activity_goals WHERE profile=? AND tag=?")
                .bind(profile)
                .bind(tag)
                .execute(&mut *tx)
                .await?;
        }
        Update::Review {
            reference,
            expected,
            revision,
        } => {
            let current: i64 = query_scalar("SELECT coalesce(max(id),0) FROM activity_revisions")
                .fetch_one(&mut *tx)
                .await?;
            if current != revision
                || o.revision != revision
                || expected.as_ref().is_some_and(|v| {
                    v.trim().is_empty() || v.len() > 4096 || v.chars().any(char::is_control)
                })
            {
                return Err(outdated());
            }
            let (_, i, p) = references(profile, o)
                .find(|r| r.0 == reference)
                .ok_or_else(outdated)?;
            let digest = |label: &str| opaque(profile, label.trim());
            let prior = o.previous.as_ref().and_then(|rows| rows.get(i));
            // Only equality digests, never profile text, are saved. A second
            // submission cannot overwrite the first human judgment.
            let inserted=query("INSERT OR IGNORE INTO activity_reviews(profile,reference,day,revision,prediction,previous,expected,prior_available,abstained)
                VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(profile).bind(reference).bind(day).bind(revision)
                .bind(p.attribution.objective.as_deref().map(digest))
                .bind(prior.and_then(|v|v.as_deref()).map(digest))
                .bind(expected.as_deref().map(digest)).bind(prior.is_some()).bind(expected.is_none())
                .execute(&mut *tx).await?.rows_affected();
            if inserted != 1 {
                return Err(outdated());
            }
        }
        _ => return Err(outdated()),
    }
    if !authorized() {
        return Err(outdated());
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn calibration(
    store: &ActivityStore,
    profile: &str,
    day: &str,
    o: &Objectives,
) -> Result<Calibration, StoreError> {
    let rows=query("SELECT reference,revision,prediction,previous,expected,prior_available,abstained FROM activity_reviews WHERE profile=? AND day=?")
        .bind(profile).bind(day).fetch_all(store.pool()).await?;
    let saved: HashMap<String, _> = rows.into_iter().map(|r| (r.get(0), r)).collect();
    let mut stats = Calibration::default();
    for (reference, _, p) in references(profile, o) {
        let attr = &p.attribution;
        let now = attr.objective.as_deref().map(|s| opaque(profile, s.trim()));
        let mut decision = "pending";
        let mut corrected = false;
        let mut revision = o.revision;
        if let Some(r) = saved.get(&reference) {
            revision = r.get(1);
            let predicted: Option<String> = r.get(2);
            let previous: Option<String> = r.get(3);
            let expected: Option<String> = r.get(4);
            stats.unclassified += usize::from(predicted.is_none());
            corrected = predicted != now;
            stats.corrected += usize::from(corrected);
            if r.get::<bool, _>(6) {
                stats.abstained += 1;
                decision = "abstained";
            } else {
                let hit = predicted == expected;
                stats.evaluated += 1;
                stats.correct += usize::from(hit);
                decision = if hit { "correct" } else { "incorrect" };
                if r.get::<bool, _>(5) {
                    stats.paired += 1;
                    stats.previous_correct += usize::from(previous == expected);
                    stats.paired_correct += usize::from(hit);
                }
            }
        } else {
            stats.unclassified += usize::from(now.is_none());
            stats.pending += 1;
        }
        stats.samples.push(Sample {
            reference,
            session_id: p.session_id,
            start_ms: p.start_ms,
            end_ms: p.end_ms,
            objective: attr.objective.clone(),
            origin: attr.origin,
            decision,
            corrected,
            revision,
        });
    }
    Ok(stats)
}

// Never re-use generated text after a partition or source policy change.
pub(crate) async fn history_matches(
    store: &ActivityStore,
    day: &str,
    policy: &str,
) -> Result<bool, StoreError> {
    let meta: Vec<String> = query_scalar(
        "SELECT CASE WHEN s.generated IS NULL THEN h.distill_json ELSE '' END
           FROM day_hour_reports h LEFT JOIN activity_stale s
             ON s.kind='hour' AND s.item=h.hour AND s.generated=h.generated_at
           WHERE h.day=?
         UNION ALL
         SELECT CASE WHEN s.generated IS NULL THEN d.standup_json ELSE '' END
           FROM day_summaries d LEFT JOIN activity_stale s
             ON s.kind='day' AND s.item=d.day AND s.generated=d.generated_at
           WHERE d.day=?",
    )
    .bind(day)
    .bind(day)
    .fetch_all(store.pool())
    .await?;
    if meta.is_empty()
        && query_scalar::<_, i64>("SELECT EXISTS(SELECT 1 FROM day_workstreams WHERE day=?)")
            .bind(day)
            .fetch_one(store.pool())
            .await?
            != 0
    {
        return Ok(false);
    }
    Ok(meta.iter().all(|raw| {
        serde_json::from_str::<Value>(raw).is_ok_and(|v| {
            v.get("policy")
                .and_then(Value::as_str)
                .is_some_and(|saved| saved == policy)
        })
    }))
}

/// Only an existing on-demand request can regenerate an unauthorized day.
/// Remove the old provider inputs and retry state prior to collecting it again.
pub(super) async fn invalidate_day(store: &ActivityStore, day: &str) -> Result<(), StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    for statement in [
        "DELETE FROM day_summaries WHERE day=?",
        "DELETE FROM day_workstreams WHERE day=?",
        "DELETE FROM day_hour_reports WHERE day=?",
        "DELETE FROM day_intelligence_runs WHERE substr(key,instr(key,':')+1,10)=?",
    ] {
        query(statement).bind(day).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn memory_namespace(
    store: &ActivityStore,
    owner: &str,
) -> Result<String, StoreError> {
    let salt: String = query_scalar("SELECT salt FROM activity_identity WHERE id=1")
        .fetch_one(store.pool())
        .await?;
    Ok(opaque(&salt, owner))
}

/// Only local, content-free spans can outlive raw evidence. External facts
/// must be reproduced from the current authorized bindings on every read.
pub(super) async fn project_facts(
    window: &super::history::Window<'_>,
    revision: i64,
    mut fresh: Vec<super::history::Fact>,
    persist: bool,
) -> Result<Vec<super::history::Fact>, StoreError> {
    use crate::activity::settings::Layer;
    let mut tx = window
        .store
        .pool()
        .begin_with(if persist { "BEGIN IMMEDIATE" } else { "BEGIN" })
        .await?;
    let current: i64 = query_scalar("SELECT coalesce(max(id),0) FROM activity_revisions")
        .fetch_one(&mut *tx)
        .await?;
    if current != revision {
        return Err(outdated());
    }
    let owner = window.scope.owner();
    let policy = opaque(
        &window.settings.evidence_policy(),
        &window.settings.evidence_generation.to_string(),
    );
    let from = window
        .from
        .max(window.settings.floor(Layer::Project, window.now))
        .timestamp_millis();
    let live = window.settings.detail_floor(window.now).timestamp_millis();
    let to = window.to.min(window.now).timestamp_millis();
    if persist {
        // Clearing a grant also evicts entries outside the requested page.
        for source in window.scope.unavailable() {
            query("DELETE FROM project_facts WHERE owner=? AND id IN (SELECT fact FROM fact_dependencies WHERE source=?)")
            .bind(owner).bind(format!("{source:?}")).execute(&mut *tx).await?;
        }
        query(
            "DELETE FROM project_facts WHERE owner=? AND (policy<>? OR
        (start_ms>=? AND end_ms<=? AND end_ms>?))",
        )
        .bind(owner)
        .bind(&policy)
        .bind(from)
        .bind(to)
        .bind(live)
        .execute(&mut *tx)
        .await?;
    }
    let removed =
        query("SELECT start_ms,end_ms FROM activity_removals WHERE start_ms<? AND end_ms>?")
            .bind(to)
            .bind(from)
            .fetch_all(&mut *tx)
            .await?;
    fresh.retain(|f| {
        !removed
            .iter()
            .any(|r| f.start_ms < r.get::<i64, _>(1) && f.end_ms > r.get::<i64, _>(0))
    });
    if persist {
        for f in &fresh {
            query("INSERT OR REPLACE INTO project_facts VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(&f.reference)
                .bind(owner)
                .bind(&f.project)
                .bind(&f.kind)
                .bind(json!(f.certainty).to_string())
                .bind(f.start_ms)
                .bind(f.end_ms)
                .bind(&policy)
                .bind(revision)
                .execute(&mut *tx)
                .await?;
            for proof in &f.dependencies {
                query("INSERT OR IGNORE INTO fact_dependencies VALUES(?,?,?)")
                    .bind(&f.reference)
                    .bind(&f.source)
                    .bind(proof)
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }
    if from < live {
        let rows=query("SELECT id,project,kind,certainty,start_ms,end_ms FROM project_facts f WHERE owner=? AND policy=?
            AND end_ms>? AND start_ms<? AND end_ms<=?
            AND EXISTS(SELECT 1 FROM fact_dependencies WHERE fact=f.id AND source='local')
            AND NOT EXISTS(SELECT 1 FROM activity_removals r WHERE r.end_ms>f.start_ms AND r.start_ms<f.end_ms)")
            .bind(owner).bind(policy).bind(from).bind(to).bind(live).fetch_all(&mut *tx).await?;
        for r in rows {
            fresh.push(super::history::Fact {
                reference: r.get(0),
                project: r.get(1),
                item: None,
                kind: r.get(2),
                certainty: serde_json::from_str(r.get(3)).map_err(|_| outdated())?,
                start_ms: r.get::<i64, _>(4).max(from),
                end_ms: r.get::<i64, _>(5).min(to),
                origin_expired: true,
                source: "local".into(),
                dependencies: vec![],
            });
        }
    }
    tx.commit().await?;
    Ok(fresh)
}
