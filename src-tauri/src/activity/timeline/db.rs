//! The timeline's tables in `activity.sqlite3` (migration 2,
//! `activity_timeline`): persisting builder events and reading days, session
//! details, and search results. Every batch is written in one transaction
//! together with the ETL state and the processing cursor, so a restart never
//! processes a frame twice or skips one.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::query::query;
use sqlx::row::Row;
use sqlx_sqlite::{SqliteConnection, SqliteRow};

use super::builder::{BuilderState, GapKind, GapRecord, OpenSession, TimelineEvent, WindowSeen};
use super::categorize::{categorize, Category, SessionEvidence, WindowSample};
use super::context::ContextKind;
use super::stats::{Evidence, ParallelInterval, Span};
use crate::activity::settings::ActivitySettings;
use crate::activity::store::parse_time;
use crate::activity::store::{
    advance_cursor_on, timestamp, ActivityStore, PauseReason, StoreError, TIMELINE_CONSUMER,
};

/// A search document covers one window (title + URL) for at most this long,
/// so a result points within 5 minutes of when the text was on screen.
pub const DOC_SPAN: Duration = Duration::seconds(300);
/// Distinct lines kept per search document.
const DOC_BODY_LIMIT: usize = 32_000;
/// Captured text the categorizer reads per session.
const EVIDENCE_TEXT_LIMIT: usize = 20_000;
const EVIDENCE_WINDOWS: i64 = 50;
const EVIDENCE_DOCS: i64 = 40;
pub(crate) const DETAIL_WINDOWS: i64 = 20;
const EXCERPT_CHARS: usize = 1500;

/// A recording interval (meeting audio) from the main database.
pub type Interval = (DateTime<Utc>, DateTime<Utc>);

/// The search document currently receiving text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDoc {
    pub rowid: i64,
    pub session_row_id: i64,
    pub window_title: String,
    pub browser_url: String,
    pub started_at: DateTime<Utc>,
}

/// Everything the ETL needs to resume exactly where it stopped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EtlState {
    #[serde(skip)]
    pub removal_revision: i64,
    pub builder: BuilderState,
    /// `timeline_sessions.id` of `builder.open`.
    pub open_row_id: Option<i64>,
    pub doc: Option<OpenDoc>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSessionDto {
    pub id: i64,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub context_kind: Option<ContextKind>,
    pub context: Option<String>,
    pub started_at: String,
    pub ended_at: String,
    pub duration_ms: i64,
    pub active: bool,
    pub category: Category,
    pub confidence: f64,
    /// The most-seen window title.
    pub window_title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineGapDto {
    pub id: i64,
    pub started_at: String,
    pub ended_at: String,
    pub duration_ms: i64,
    pub kind: GapKind,
    pub pause_reason: Option<PauseReason>,
    /// Still going on at read time (synthesized up to "now", not stored yet;
    /// `id` is 0). Stored gaps are always `false`.
    pub ongoing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineWindowDto {
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub frame_count: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSessionDetailDto {
    pub session: TimelineSessionDto,
    pub windows: Vec<TimelineWindowDto>,
    pub text_excerpt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSearchResultDto {
    pub session_id: i64,
    pub app_name: String,
    #[serde(skip)]
    pub bundle_id: Option<String>,
    /// The session's persisted browser domain, for exclusion filtering: a
    /// document written before the URL was known has no URL of its own.
    #[serde(skip)]
    pub session_domain: Option<String>,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub seen_at: String,
    pub snippet: String,
}

fn non_empty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

fn pause_reason_from_db(value: Option<&str>) -> Option<PauseReason> {
    match value? {
        "manual" => Some(PauseReason::Manual),
        "work_hours" => Some(PauseReason::WorkHours),
        "low_disk" => Some(PauseReason::LowDisk),
        "protected_video" => Some(PauseReason::ProtectedVideo),
        _ => None,
    }
}

/// `existing` plus the lines of `text` it does not have yet, within the
/// document limit; `None` when nothing is new.
fn merged_body(existing: &str, text: &str) -> Option<String> {
    let seen: HashSet<&str> = existing.lines().map(str::trim).collect();
    let mut added_lines: HashSet<&str> = HashSet::new();
    let mut added = String::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if seen.contains(line) || !added_lines.insert(line) {
            continue;
        }
        if existing.len() + added.len() + line.len() + 1 > DOC_BODY_LIMIT {
            break;
        }
        added.push_str(line);
        added.push('\n');
    }
    (!added.is_empty()).then(|| format!("{existing}{added}"))
}

pub async fn load_state(store: &ActivityStore) -> Result<EtlState, StoreError> {
    let row = query("SELECT (SELECT state_json FROM timeline_state WHERE id=1),coalesce(max(revision),0) FROM activity_removals")
        .fetch_optional(store.pool())
        .await?;
    let mut state: EtlState = match row.as_ref().and_then(|r| r.get::<Option<&str>, _>(0)) {
        Some(raw) => serde_json::from_str(raw).unwrap_or_else(|error| {
            tracing::warn!(%error, "activity timeline: unreadable ETL state, starting over");
            EtlState::default()
        }),
        None => EtlState::default(),
    };
    state.removal_revision = row.map_or(0, |r| r.get(1));
    Ok(state)
}

async fn save_state(conn: &mut SqliteConnection, state: &EtlState) -> Result<(), StoreError> {
    let json = serde_json::to_string(state)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    query(
        "INSERT INTO timeline_state (id, state_json, updated_at) VALUES (1, ?, ?)
         ON CONFLICT(id) DO UPDATE SET state_json = excluded.state_json,
            updated_at = excluded.updated_at",
    )
    .bind(json)
    .bind(timestamp(Utc::now()))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The body of the search document receiving text, kept while a batch
/// writes to it: read once, merged in memory, and written once when the
/// document stops receiving text or the batch ends (an FTS5 update
/// re-indexes the whole body, so one per frame would re-tokenize up to
/// 32k chars every capture tick).
struct PendingBody {
    rowid: i64,
    body: String,
    changed: bool,
}

async fn flush_body(
    conn: &mut SqliteConnection,
    pending: &mut Option<PendingBody>,
) -> Result<(), StoreError> {
    if let Some(body) = pending.take().filter(|body| body.changed) {
        query("UPDATE timeline_search SET body = ? WHERE rowid = ?")
            .bind(body.body)
            .bind(body.rowid)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Writes `events`, the active session, the state, and (for frame batches)
/// the cursor in one transaction. On error nothing is written and the caller
/// must reload the state.
pub async fn persist_batch(
    store: &ActivityStore,
    state: &mut EtlState,
    events: &[TimelineEvent],
    meetings: &[Interval],
    cursor: Option<(i64, DateTime<Utc>)>,
) -> Result<(), StoreError> {
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    let revision: i64 = query("SELECT coalesce(max(revision),0) FROM activity_removals")
        .fetch_one(&mut *tx)
        .await?
        .get(0);
    if revision != state.removal_revision {
        return Err(StoreError::Io(std::io::Error::other(
            "Activity changed during processing",
        )));
    }
    let mut pending = None;
    for event in events {
        apply(&mut tx, state, event, meetings, &mut pending).await?;
    }
    flush_body(&mut tx, &mut pending).await?;
    if let (Some(open), Some(row_id)) = (state.builder.open.clone(), state.open_row_id) {
        update_session(&mut tx, row_id, &open, "active", meetings).await?;
    }
    save_state(&mut tx, state).await?;
    if let Some((last_frame_id, last_frame_at)) = cursor {
        advance_cursor_on(&mut tx, TIMELINE_CONSUMER, last_frame_id, last_frame_at).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn apply(
    conn: &mut SqliteConnection,
    state: &mut EtlState,
    event: &TimelineEvent,
    meetings: &[Interval],
    pending: &mut Option<PendingBody>,
) -> Result<(), StoreError> {
    if !matches!(event, TimelineEvent::Window(_)) {
        // The session's evidence (read when it closes) includes the body.
        flush_body(conn, pending).await?;
    }
    match event {
        TimelineEvent::Opened(session) => {
            // Defensive: the builder closes before it opens, but a lost state
            // must never leave two active rows.
            query("UPDATE timeline_sessions SET status = 'closed' WHERE status = 'active'")
                .execute(&mut *conn)
                .await?;
            let id = query(
                "INSERT INTO timeline_sessions
                    (app_name, bundle_id, context_kind, context, started_at, ended_at, duration_ms,
                     first_frame_id, last_frame_id, frame_count, idle_frame_count, status, category)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', 'idle_personal')",
            )
            .bind(&session.app_name)
            .bind(&session.bundle_id)
            .bind(
                session
                    .context
                    .as_ref()
                    .map(|context| context.kind.as_str()),
            )
            .bind(
                session
                    .context
                    .as_ref()
                    .map(|context| context.value.as_str()),
            )
            .bind(timestamp(session.started_at))
            .bind(timestamp(session.ended_at))
            .bind(session.duration().num_milliseconds())
            .bind(session.first_frame_id)
            .bind(session.last_frame_id)
            .bind(i64::from(session.frame_count))
            .bind(i64::from(session.idle_frame_count))
            .execute(&mut *conn)
            .await?
            .last_insert_rowid();
            state.open_row_id = Some(id);
            state.doc = None;
        }
        TimelineEvent::Window(window) => {
            if let Some(session_row_id) = state.open_row_id {
                record_window(conn, state, session_row_id, window, pending).await?;
            }
        }
        TimelineEvent::Closed(session) => {
            if let Some(row_id) = state.open_row_id.take() {
                update_session(conn, row_id, session, "closed", meetings).await?;
            }
            state.doc = None;
        }
        TimelineEvent::Gap(gap) => insert_gap(conn, gap).await?,
    }
    Ok(())
}

async fn insert_gap(conn: &mut SqliteConnection, gap: &GapRecord) -> Result<(), StoreError> {
    query(
        "INSERT INTO timeline_gaps (started_at, ended_at, duration_ms, kind, pause_reason)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(timestamp(gap.started_at))
    .bind(timestamp(gap.ended_at))
    .bind((gap.ended_at - gap.started_at).num_milliseconds())
    // Preserve the original CHECK constraint for readers of schema 2.
    .bind(match gap.kind {
        GapKind::Paused | GapKind::Idle => gap.kind.as_db(),
        _ => "sleep",
    })
    .bind(gap.pause_reason.map(PauseReason::as_str))
    .execute(&mut *conn)
    .await?;
    query("INSERT INTO timeline_gap_evidence(gap_id,kind) VALUES(last_insert_rowid(),?)")
        .bind(gap.kind.as_db())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn record_window(
    conn: &mut SqliteConnection,
    state: &mut EtlState,
    session_row_id: i64,
    window: &WindowSeen,
    pending: &mut Option<PendingBody>,
) -> Result<(), StoreError> {
    let title = window.window_title.clone().unwrap_or_default();
    let url = window.browser_url.clone().unwrap_or_default();
    let at = timestamp(window.at);
    query(
        "INSERT INTO timeline_session_windows
            (session_id, window_title, browser_url, first_seen_at, last_seen_at, frame_count)
         VALUES (?, ?, ?, ?, ?, 1)
         ON CONFLICT(session_id, window_title, browser_url) DO UPDATE SET
            last_seen_at = excluded.last_seen_at,
            frame_count = timeline_session_windows.frame_count + 1",
    )
    .bind(session_row_id)
    .bind(&title)
    .bind(&url)
    .bind(&at)
    .bind(&at)
    .execute(&mut *conn)
    .await?;

    let current = state
        .doc
        .as_ref()
        .filter(|doc| {
            doc.session_row_id == session_row_id
                && doc.window_title == title
                && doc.browser_url == url
                && window.at - doc.started_at < DOC_SPAN
        })
        .map(|doc| doc.rowid);
    if let Some(rowid) = current {
        if let Some(text) = &window.text {
            if pending.as_ref().map(|body| body.rowid) != Some(rowid) {
                flush_body(conn, pending).await?;
                let body: String = query("SELECT body FROM timeline_search WHERE rowid = ?")
                    .bind(rowid)
                    .fetch_optional(&mut *conn)
                    .await?
                    .map(|row| row.get(0))
                    .unwrap_or_default();
                *pending = Some(PendingBody {
                    rowid,
                    body,
                    changed: false,
                });
            }
            if let Some(open) = pending.as_mut() {
                if let Some(body) = merged_body(&open.body, text) {
                    open.body = body;
                    open.changed = true;
                }
            }
        }
        return Ok(());
    }

    flush_body(conn, pending).await?;
    let body = window
        .text
        .as_deref()
        .and_then(|text| merged_body("", text))
        .unwrap_or_default();
    let rowid = query(
        "INSERT INTO timeline_search (window_title, browser_url, body, session_id, seen_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&title)
    .bind(&url)
    .bind(&body)
    .bind(session_row_id)
    .bind(&at)
    .execute(&mut *conn)
    .await?
    .last_insert_rowid();
    *pending = Some(PendingBody {
        rowid,
        body,
        changed: false,
    });
    query(
        "UPDATE timeline_sessions
         SET search_rowid_first = COALESCE(search_rowid_first, ?), search_rowid_last = ?
         WHERE id = ?",
    )
    .bind(rowid)
    .bind(rowid)
    .bind(session_row_id)
    .execute(&mut *conn)
    .await?;
    state.doc = Some(OpenDoc {
        rowid,
        session_row_id,
        window_title: title,
        browser_url: url,
        started_at: window.at,
    });
    Ok(())
}

async fn session_evidence_rows(
    conn: &mut SqliteConnection,
    row_id: i64,
) -> Result<(Vec<WindowSample>, String), StoreError> {
    let windows = query(
        "SELECT window_title, browser_url, frame_count FROM timeline_session_windows
         WHERE session_id = ? ORDER BY frame_count DESC LIMIT ?",
    )
    .bind(row_id)
    .bind(EVIDENCE_WINDOWS)
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| WindowSample {
        title: row.get(0),
        url: row.get(1),
        frames: u32::try_from(row.get::<i64, _>(2)).unwrap_or(u32::MAX),
    })
    .collect();
    let bodies = query(
        "SELECT body FROM timeline_search
         WHERE rowid BETWEEN
            (SELECT search_rowid_first FROM timeline_sessions WHERE id = ?1)
            AND (SELECT search_rowid_last FROM timeline_sessions WHERE id = ?1)
           AND session_id = ?1
         ORDER BY rowid LIMIT ?2",
    )
    .bind(row_id)
    .bind(EVIDENCE_DOCS)
    .fetch_all(&mut *conn)
    .await?;
    let mut text = String::new();
    for row in &bodies {
        let body: &str = row.get(0);
        if text.len() + body.len() > EVIDENCE_TEXT_LIMIT {
            break;
        }
        text.push_str(body);
    }
    Ok((windows, text))
}

async fn update_session(
    conn: &mut SqliteConnection,
    row_id: i64,
    session: &OpenSession,
    status: &str,
    meetings: &[Interval],
) -> Result<(), StoreError> {
    let (windows, text) = session_evidence_rows(conn, row_id).await?;
    let meeting_audio = meetings
        .iter()
        .any(|(start, end)| *start < session.ended_at && *end > session.started_at);
    let (category, confidence) = categorize(&SessionEvidence {
        app_name: &session.app_name,
        bundle_id: session.bundle_id.as_deref(),
        windows: &windows,
        text: &text,
        meeting_audio,
    });
    query(
        "UPDATE timeline_sessions SET
            context_kind = ?, context = ?, ended_at = ?, duration_ms = ?, last_frame_id = ?,
            frame_count = ?, idle_frame_count = ?, status = ?, category = ?, confidence = ?,
            meeting_audio = ?
         WHERE id = ?",
    )
    .bind(
        session
            .context
            .as_ref()
            .map(|context| context.kind.as_str()),
    )
    .bind(
        session
            .context
            .as_ref()
            .map(|context| context.value.as_str()),
    )
    .bind(timestamp(session.ended_at))
    .bind(session.duration().num_milliseconds())
    .bind(session.last_frame_id)
    .bind(i64::from(session.frame_count))
    .bind(i64::from(session.idle_frame_count))
    .bind(status)
    // The old category CHECK cannot encode Unknown. Confidence below the
    // floor disambiguates this compatibility value on both old and new rows.
    .bind(if category == Category::Unknown {
        "idle_personal"
    } else {
        category.as_db()
    })
    .bind(f64::from(confidence))
    .bind(meeting_audio)
    .bind(row_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

const SESSION_COLUMNS: &str = "s.id, s.app_name, s.bundle_id, s.context_kind, s.context,
    s.started_at, s.ended_at, s.duration_ms, s.status, s.category, s.confidence,
    (SELECT w.window_title FROM timeline_session_windows w
      WHERE w.session_id = s.id AND w.window_title <> '' AND w.rowid<=?
      ORDER BY w.frame_count DESC,w.first_seen_at,w.rowid LIMIT 1)";

fn session_dto(row: &SqliteRow) -> TimelineSessionDto {
    TimelineSessionDto {
        id: row.get(0),
        app_name: row.get(1),
        bundle_id: row.get(2),
        context_kind: row.get::<Option<&str>, _>(3).and_then(ContextKind::parse),
        context: row.get(4),
        started_at: row.get(5),
        ended_at: row.get(6),
        duration_ms: row.get(7),
        active: row.get::<&str, _>(8) == "active",
        category: if row.get::<f64, _>(10) < f64::from(super::categorize::CONFIDENCE_FLOOR) {
            Category::Unknown
        } else {
            Category::from_db(row.get::<&str, _>(9))
        },
        confidence: row.get(10),
        window_title: row.get(11),
    }
}

fn gap_dto(row: &SqliteRow) -> TimelineGapDto {
    TimelineGapDto {
        id: row.get(0),
        started_at: row.get(1),
        ended_at: row.get(2),
        duration_ms: row.get(3),
        kind: GapKind::from_db(row.get::<&str, _>(4)),
        pause_reason: pause_reason_from_db(row.get::<Option<&str>, _>(5)),
        ongoing: false,
    }
}

#[cfg(test)]
pub async fn sessions_between(
    store: &ActivityStore,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<TimelineSessionDto>, StoreError> {
    sessions_through(store, from, to, super::agent_tools::pages::Cut::LIVE).await
}

/// Sessions overlapping `[from, to)`, oldest first, bounded before the title lookup.
pub(super) async fn sessions_through(
    store: &ActivityStore,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    cut: super::agent_tools::pages::Cut,
) -> Result<Vec<TimelineSessionDto>, StoreError> {
    let rows = query(&format!(
        "SELECT {SESSION_COLUMNS} FROM timeline_sessions s
         WHERE s.id<=? AND s.started_at < ? AND s.ended_at > ? ORDER BY s.started_at, s.id"
    ))
    .bind(cut.windows)
    .bind(cut.sessions)
    .bind(timestamp(to))
    .bind(timestamp(from))
    .fetch_all(store.pool())
    .await?;
    Ok(rows.iter().map(session_dto).collect())
}

/// Gaps overlapping `[from, to)`, oldest first.
pub async fn gaps_between(
    store: &ActivityStore,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<TimelineGapDto>, StoreError> {
    let rows = query(
        "SELECT id, started_at, ended_at, duration_ms, COALESCE((SELECT kind FROM timeline_gap_evidence WHERE gap_id=timeline_gaps.id), kind), pause_reason FROM timeline_gaps
         WHERE started_at < ? AND ended_at > ? ORDER BY started_at, id",
    )
    .bind(timestamp(to))
    .bind(timestamp(from))
    .fetch_all(store.pool())
    .await?;
    Ok(rows.iter().map(gap_dto).collect())
}

pub async fn session_detail(
    store: &ActivityStore,
    id: i64,
) -> Result<Option<TimelineSessionDetailDto>, StoreError> {
    session_detail_at(store, id, None).await
}
pub(super) async fn session_detail_at(
    store: &ActivityStore,
    id: i64,
    cut: Option<super::agent_tools::pages::Cut>,
) -> Result<Option<TimelineSessionDetailDto>, StoreError> {
    let Some(row) = query(&format!(
        "SELECT {SESSION_COLUMNS} FROM timeline_sessions s WHERE s.id = ?"
    ))
    .bind(cut.map_or(i64::MAX, |c| c.windows))
    .bind(id)
    .fetch_optional(store.pool())
    .await?
    else {
        return Ok(None);
    };
    let session = session_dto(&row);
    let windows = query(
        "SELECT window_title, browser_url, first_seen_at, last_seen_at, frame_count
         FROM timeline_session_windows WHERE session_id = ? AND rowid<=?
         ORDER BY frame_count DESC, first_seen_at, rowid LIMIT ?",
    )
    .bind(id)
    .bind(cut.map_or(i64::MAX, |c| c.windows))
    .bind(if cut.is_some() { -1 } else { DETAIL_WINDOWS })
    .fetch_all(store.pool())
    .await?
    .iter()
    .map(|row| TimelineWindowDto {
        window_title: non_empty(row.get(0)),
        browser_url: non_empty(row.get(1)),
        first_seen_at: row.get(2),
        last_seen_at: row.get(3),
        frame_count: row.get(4),
    })
    .collect();
    let excerpt: Option<String> = query(
        "SELECT body FROM timeline_search
         WHERE rowid BETWEEN
            (SELECT search_rowid_first FROM timeline_sessions WHERE id = ?1)
            AND (SELECT search_rowid_last FROM timeline_sessions WHERE id = ?1)
           AND session_id = ?1 AND body <> ''
         AND rowid<=?2 ORDER BY length(body) DESC,rowid LIMIT 1",
    )
    .bind(id)
    .bind(cut.map_or(i64::MAX, |c| c.search))
    .fetch_optional(store.pool())
    .await?
    .map(|row| row.get::<String, _>(0))
    .map(|body| {
        if cut.is_none() {
            body.chars().take(EXCERPT_CHARS).collect::<String>()
        } else {
            body
        }
    })
    .and_then(non_empty);
    Ok(Some(TimelineSessionDetailDto {
        session,
        windows,
        text_excerpt: excerpt,
    }))
}

/// The user's words as an FTS5 query: every word must appear (any column),
/// the last one as a prefix. FTS5 syntax in the input is neutralized.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|term| term.replace('"', ""))
        .filter(|term| term.chars().any(char::is_alphanumeric))
        .map(|term| format!("\"{term}\""))
        .collect();
    let last = terms.len().checked_sub(1)?;
    Some(
        terms
            .iter()
            .enumerate()
            .map(|(index, term)| {
                if index == last {
                    format!("{term}*")
                } else {
                    term.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Best matches first among documents seen in `[from, to)`; `offset` pages
/// through the ranked results.
pub async fn search(
    store: &ActivityStore,
    input: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    limit: u32,
    offset: u32,
) -> Result<Vec<TimelineSearchResultDto>, StoreError> {
    search_retained(
        store,
        input,
        (from, to),
        limit,
        offset,
        DateTime::UNIX_EPOCH,
        super::agent_tools::pages::Cut::LIVE,
    )
    .await
}
pub(super) async fn search_retained(
    store: &ActivityStore,
    input: &str,
    (from, to): Interval,
    limit: u32,
    offset: u32,
    floor: DateTime<Utc>,
    cut: super::agent_tools::pages::Cut,
) -> Result<Vec<TimelineSearchResultDto>, StoreError> {
    let Some(expression) = fts_query(input) else {
        return Ok(Vec::new());
    };
    let rows = query(
        "SELECT timeline_search.session_id, timeline_search.seen_at,
                timeline_search.window_title, timeline_search.browser_url,
                snippet(timeline_search, -1, '', '', '\u{2026}', 16),
                s.app_name, s.bundle_id,
                CASE WHEN s.context_kind = 'domain' THEN s.context END
         FROM timeline_search JOIN timeline_sessions s ON s.id = timeline_search.session_id
         WHERE timeline_search MATCH ? AND s.started_at>=?
           AND timeline_search.seen_at >= ? AND timeline_search.seen_at < ?
         AND timeline_search.rowid<=? AND s.id<=? ORDER BY bm25(timeline_search), timeline_search.seen_at DESC,timeline_search.rowid
         LIMIT ? OFFSET ?",
    )
    .bind(expression)
    .bind(timestamp(floor))
    .bind(timestamp(from))
    .bind(timestamp(to))
    .bind(cut.search).bind(cut.sessions)
    .bind(i64::from(limit))
    .bind(i64::from(offset))
    .fetch_all(store.pool())
    .await?;
    Ok(rows
        .iter()
        .map(|row| TimelineSearchResultDto {
            session_id: row.get(0),
            seen_at: row.get(1),
            window_title: non_empty(row.get(2)),
            browser_url: non_empty(row.get(3)),
            snippet: row.get(4),
            app_name: row.get(5),
            bundle_id: row.get(6),
            session_domain: row.get(7),
        })
        .collect())
}

fn append(runs: &mut Vec<Span>, span: Span) {
    if let Some(last) = runs
        .last_mut()
        .filter(|last| last.0 <= span.0 && last.1 >= span.0)
    {
        last.1 = last.1.max(span.1);
    } else {
        runs.push(span);
    }
}

/// Read numerical evidence only, in capture order and no farther than the
/// committed timeline cursor. Extend the query past the end to settle a
/// provisional last interaction even across a local midnight.
pub(super) async fn presence(
    store: &ActivityStore,
    range: Interval,
    now: DateTime<Utc>,
    limit: u32,
    cursor: i64,
    inputs_through: i64,
    e: &mut Evidence,
) -> Result<(), StoreError> {
    use futures_util::TryStreamExt;
    let threshold = Duration::minutes(i64::from(limit.clamp(1, 60)));
    let from = range.0 - Duration::seconds(3);
    let to = now.min(range.1 + threshold + Duration::seconds(4));
    let events=query("SELECT occurred_at FROM input_events WHERE occurred_at>=? AND occurred_at<? AND kind IN ('click','key') AND id<=? ORDER BY occurred_at")
        .bind(timestamp(from)).bind(timestamp(to)).bind(inputs_through).fetch_all(store.pool()).await?;
    let inputs: Vec<_> = events
        .iter()
        .filter_map(|r| parse_time(r.get(0)).map(|t| t.timestamp_millis()))
        .collect();
    let mut rows=query("SELECT captured_at,input_idle_ms,text_id,
        (lower(window_title) LIKE '%.pdf%' OR lower(browser_url) LIKE '%/docs/%' OR lower(window_title) LIKE '%documentation%'),
        (lower(window_title) LIKE '%build progress%' OR lower(window_title) LIKE '%deployment status%')
        FROM frames WHERE captured_at>=? AND captured_at<? AND id<=? ORDER BY captured_at,id")
        .bind(timestamp(from)).bind(timestamp(to)).bind(cursor).fetch(store.pool());
    let mut previous = None;
    let mut rollback = Vec::new();
    while let Some(row) = rows.try_next().await? {
        let Some(time) = parse_time(row.get(0)) else {
            continue;
        };
        let at = time.timestamp_millis();
        let idle: Option<i64> = row.get(1);
        let text: Option<i64> = row.get(2);
        let stable = previous.is_some_and(|(t, id)| at - t <= 3000 && text == id);
        previous = Some((at, text));
        let event = inputs
            .partition_point(|&i| i <= at)
            .checked_sub(1)
            .map(|idx| inputs[idx]);
        let system = idle.filter(|v| *v >= 0).map(|idle| at.saturating_sub(idle));
        let Some(last) = system.into_iter().chain(event).max() else {
            continue;
        };
        let elapsed = at.saturating_sub(last);
        let sample = (at, at + 2000);
        if elapsed >= threshold.num_milliseconds() {
            // Roll back the trailing tick/grace period, not earlier observed input.
            append(&mut rollback, (last, at));
        } else if elapsed <= 3000 {
            append(&mut e.interaction, sample);
        } else if stable && row.get::<Option<bool>, _>(3) == Some(true) {
            append(&mut e.reading, sample);
        } else if stable && row.get::<Option<bool>, _>(4) == Some(true) {
            append(&mut e.supervision, sample);
        }
    }
    e.interaction = super::stats::subtract(&e.interaction, &super::stats::union(rollback));
    Ok(())
}

fn gap(start: i64, end: i64, reason: &str, ongoing: bool) -> Option<TimelineGapDto> {
    let pause = pause_reason_from_db(Some(reason));
    let kind = match reason {
        "locked" => GapKind::Locked,
        "sleep" => GapKind::Sleep,
        "permissions" => GapKind::Permissions,
        "excluded" => GapKind::Excluded,
        "off" => GapKind::Off,
        "storage" | "stalled" | "key" | "unavailable" => GapKind::Error,
        _ if pause.is_some() => GapKind::Paused,
        _ => GapKind::Unknown,
    };
    Some(TimelineGapDto {
        id: -start,
        started_at: timestamp(DateTime::from_timestamp_millis(start)?),
        ended_at: timestamp(DateTime::from_timestamp_millis(end)?),
        duration_ms: end - start,
        kind,
        pause_reason: pause,
        ongoing,
    })
}

pub(super) async fn capture_evidence(
    store: &ActivityStore,
    range: Interval,
    now: DateTime<Utc>,
    e: &mut Evidence,
    gaps: &mut Vec<TimelineGapDto>,
    maximum: i64,
) -> Result<(), StoreError> {
    let start = range.0.timestamp_millis();
    let end = range.1.timestamp_millis();
    let rows=query("SELECT start_ms,end_ms,reason,level,content,id=(SELECT MAX(id) FROM capture_intervals WHERE id<=?3)
        FROM capture_intervals WHERE id<=?3 AND source='local' AND (end_ms>=?1 OR (level IS NULL AND id=(SELECT MAX(id) FROM capture_intervals WHERE id<=?3))) AND start_ms<?2 ORDER BY start_ms,id")
        .bind(start).bind(end).bind(maximum).fetch_all(store.pool()).await?;
    let mut diagnoses = Vec::new();
    for row in rows {
        let a = row.get::<i64, _>(0).max(start);
        let reason: &str = row.get(2);
        let level: Option<&str> = row.get(3);
        let open = row.get::<bool, _>(5) && level.is_none() && reason != "clock";
        let b = if open {
            end
        } else {
            row.get::<i64, _>(1).min(end)
        };
        if a >= b {
            continue;
        }
        let run = (a, b);
        if let Some(level) = level {
            e.local.push(run);
            if matches!(level, "contextual" | "intelligent") {
                e.contextual.push(run);
            }
            if level == "intelligent" && row.get::<bool, _>(4) {
                e.content.push(run);
            }
        } else {
            if matches!(
                reason,
                "permissions" | "storage" | "key" | "stalled" | "unavailable" | "low_disk"
            ) {
                e.failures.push(run);
            }
            if pause_reason_from_db(Some(reason)).is_some() {
                e.pauses.push(run);
            }
            if let Some(g) = gap(a, b, reason, open && range.1 == now) {
                diagnoses.push(g);
            }
        }
    }
    for p in super::etl::pause_spans(store, range.0, range.1).await? {
        let a = p.started_at.timestamp_millis().max(start);
        let b = p.ended_at.unwrap_or(range.1).timestamp_millis().min(end);
        if a >= b {
            continue;
        }
        e.pauses.push((a, b));
        if p.reason == PauseReason::LowDisk {
            e.failures.push((a, b));
        }
        if let Some(g) = gap(
            a,
            b,
            p.reason.as_str(),
            p.ended_at.is_none() && range.1 == now,
        ) {
            diagnoses.push(g);
        }
    }
    // Exact observations take precedence over inferred gaps; keep any
    // remaining pieces as unknown rather than spreading a pause by majority.
    let mut covered = Vec::new();
    let mut result = Vec::new();
    let mut inferred = std::mem::take(gaps);
    for mut item in diagnoses.into_iter().chain(inferred.drain(..).map(|mut g| {
        if g.kind == GapKind::Paused && !e.pauses.is_empty() {
            g.kind = GapKind::Unknown;
            g.pause_reason = None;
        }
        g
    })) {
        let Some((lo, hi)) = super::stats::span(&item.started_at, &item.ended_at) else {
            continue;
        };
        let run = (lo.max(start), hi.min(end));
        if run.0 >= run.1 {
            continue;
        }
        let parts = super::stats::subtract(&[run], &covered);
        if parts.is_empty() {
            continue;
        }
        for (a, b) in parts {
            item.started_at = timestamp(DateTime::from_timestamp_millis(a).unwrap());
            item.ended_at = timestamp(DateTime::from_timestamp_millis(b).unwrap());
            item.duration_ms = b - a;
            let mut piece = item.clone();
            piece.ongoing &= b == end;
            result.push(piece);
        }
        if covered.last().is_some_and(|last| last.1 > run.0) {
            covered.push(run);
            covered = super::stats::union(covered);
        } else {
            append(&mut covered, run);
        }
    }
    result.sort_by(|a, b| a.started_at.cmp(&b.started_at));
    *gaps = result;
    Ok(())
}

pub(super) async fn parallel_evidence(
    store: &ActivityStore,
    settings: &ActivitySettings,
    range: Interval,
    through: i64,
    e: &mut Evidence,
) -> Result<(), StoreError> {
    if !settings.audio_activity && !settings.window_visibility {
        return Ok(());
    }
    let rows=query("SELECT start_ms,end_ms,app_name,bundle_id,signal,state FROM parallel_intervals WHERE end_ms>=? AND start_ms<? AND id<=? ORDER BY start_ms,id")
        .bind(range.0.timestamp_millis()).bind(range.1.timestamp_millis()).bind(through).fetch_all(store.pool()).await?;
    for row in rows {
        let app_name: String = row.get(2);
        let signal: String = row.get(4);
        if !(if signal == "visibility" {
            settings.window_visibility
        } else {
            settings.audio_activity
        }) || super::session_excluded(&app_name, Some(row.get(3)), None, None, settings)
        {
            continue;
        }
        e.parallel.push(ParallelInterval {
            app_name,
            signal,
            state: row.get(5),
            start_ms: row.get(0),
            end_ms: row.get(1),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_body_adds_only_new_lines() {
        let body = merged_body("", "alpha\nbeta\n\nalpha").unwrap();
        assert_eq!(body, "alpha\nbeta\n");
        assert_eq!(merged_body(&body, "beta\nalpha"), None);
        assert_eq!(
            merged_body(&body, "gamma\nbeta").unwrap(),
            "alpha\nbeta\ngamma\n"
        );
    }

    #[test]
    fn fts_query_quotes_terms_and_prefixes_the_last() {
        assert_eq!(
            fts_query("timeline sqlx").as_deref(),
            Some("\"timeline\" \"sqlx\"*")
        );
        assert_eq!(
            fts_query("a\" OR b NEAR(").as_deref(),
            Some("\"a\" \"OR\" \"b\" \"NEAR(\"*")
        );
        assert_eq!(fts_query("  -- "), None);
    }
}
