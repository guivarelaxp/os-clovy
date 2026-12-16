//! The activity timeline: an incremental ETL from captured frames to app
//! sessions (with browser domain / editor workspace context), classified gaps,
//! deterministic categories, day statistics, and FTS5 search, all in the
//! encrypted activity database. Read by the "Today" view and the agent tools.
//! Contract and schema: `docs/activity-timeline.md`.
//!
//! Layout: `builder` (pure frames → events state machine), `context`,
//! `categorize`, `stats` (pure), `db` (tables, persistence, queries), `etl`
//! (one pass), `agent_tools` (`search_activity`, `get_activity_timeline`).

pub mod agent_tools;
pub mod blocks;
pub mod builder;
pub mod categorize;
pub mod context;
pub mod db;
pub mod debug_import;
pub mod etl;
#[cfg(test)]
#[path = "red_tests.rs"]
mod red_tests;
pub mod stats;

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use super::engine::ActivityShared;
use super::filter::{app_is_ignored, url_matches_domains};
use super::schedule::{CaptureState, StoreStatus};
use super::settings::{ActivitySettings, Layer};
use super::store::{parse_time, timestamp, ActivityStore, StoreError, TIMELINE_CONSUMER};
use super::{ActivityRuntime, ActivityState};
use crate::domain::types::AppError;
use context::ContextKind;
use db::{
    Interval, TimelineGapDto, TimelineSearchResultDto, TimelineSessionDetailDto, TimelineSessionDto,
};
use stats::TimelineStatsDto;

/// Emitted after background ETL changes or explicit activity mutations.
pub const TIMELINE_EVENT: &str = "clovy://activity-timeline";
/// How often the background pass runs once caught up.
const PASS_INTERVAL: StdDuration = StdDuration::from_secs(30);
/// Frames a read (view, search, agent tool) may process before answering;
/// the rest of a backlog is left to the background loop.
const FOREGROUND_FRAMES: usize = 2_000;
/// Frames per lock hold in the background loop, which then yields so reads
/// can take a turn while a historical backfill runs.
const BACKGROUND_FRAMES: usize = 10_000;
const DEFAULT_SEARCH_LIMIT: u32 = 50;
const MAX_SEARCH_LIMIT: u32 = 200;
/// Smallest page of ranked search rows fetched while skipping exclusions.
const SEARCH_PAGE_MIN: u32 = 50;

/// Serializes passes from the background loop, commands, and agent tools.
static PASS_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Availability {
    Ready,
    NeverEnabled,
    Unsupported,
    KeyMissing,
    Error,
}

/// Sessions, gaps, and stats of a range after exclusions and retention.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineView {
    // Earlier context within a session may carry across a report boundary,
    // but evidence below the retention cutoff cannot seed a new attribution.
    pub(crate) evidence_floor: DateTime<Utc>,
    pub report: stats::ActivityReport,
    pub sessions: Vec<TimelineSessionDto>,
    pub gaps: Vec<TimelineGapDto>,
    pub stats: TimelineStatsDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityTimelineDto {
    pub report: Option<stats::ActivityReport>,
    pub availability: Availability,
    pub message: Option<String>,
    pub capture_enabled: bool,
    pub sessions: Vec<TimelineSessionDto>,
    pub gaps: Vec<TimelineGapDto>,
    pub stats: TimelineStatsDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityTimelineSearchDto {
    pub availability: Availability,
    pub results: Vec<TimelineSearchResultDto>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRangeRequest {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSessionRequest {
    pub id: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSearchRequest {
    pub query: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<u32>,
}

/// A session is hidden while the user's current exclusions match its app or
/// its domain: removing something from capture also removes its history
/// from the view and the agent.
pub(crate) fn session_excluded(
    app_name: &str,
    bundle_id: Option<&str>,
    domain: Option<&str>,
    url: Option<&str>,
    settings: &ActivitySettings,
) -> bool {
    app_is_ignored(app_name, bundle_id, &settings.ignored_apps)
        || domain.is_some_and(|domain| {
            url_matches_domains(&format!("https://{domain}/"), &settings.ignored_domains)
        })
        || url.is_some_and(|url| url_matches_domains(url, &settings.ignored_domains))
}

pub(crate) fn retention_floor(settings: &ActivitySettings, now: DateTime<Utc>) -> DateTime<Utc> {
    settings.detail_floor(now)
}

/// A session's detail as the "Today" view, the agent, and the MCP server may
/// show it: `None` when it is gone, ended before the retention period, or
/// excluded (app or domain). Windows on excluded URLs are dropped, and the
/// text excerpt with them, since it can come from any window of the session.
pub(crate) async fn visible_session_detail(
    store: &ActivityStore,
    settings: &ActivitySettings,
    id: i64,
    now: DateTime<Utc>,
) -> Result<Option<TimelineSessionDetailDto>, StoreError> {
    detail_at(store, settings, id, now, None).await
}

pub(crate) async fn detail_at(
    store: &ActivityStore,
    settings: &ActivitySettings,
    id: i64,
    now: DateTime<Utc>,
    cut: Option<agent_tools::pages::Cut>,
) -> Result<Option<TimelineSessionDetailDto>, StoreError> {
    let Some(mut detail) = db::session_detail_at(store, id, cut).await? else {
        return Ok(None);
    };
    let session = &detail.session;
    let domain = (session.context_kind == Some(ContextKind::Domain))
        .then_some(session.context.as_deref())
        .flatten();
    let expired = parse_time(&session.started_at)
        .map_or(true, |started| started < retention_floor(settings, now));
    if expired
        || session_excluded(
            &session.app_name,
            session.bundle_id.as_deref(),
            domain,
            None,
            settings,
        )
    {
        return Ok(None);
    }
    let app_name = session.app_name.clone();
    let shown = detail.windows.len();
    detail.windows.retain(|window| {
        !window
            .browser_url
            .as_deref()
            .is_some_and(|url| session_excluded(&app_name, None, None, Some(url), settings))
    });
    if detail.windows.len() != shown {
        detail.text_excerpt = None;
    }
    let contextual = settings.capture_level >= super::settings::CaptureLevel::Contextual;
    for w in &mut detail.windows {
        w.browser_url = w
            .browser_url
            .as_deref()
            .filter(|_| contextual && settings.capture_fields.url)
            .and_then(|s| context::committed_url(s, false));
        if !contextual || !settings.capture_fields.title {
            w.window_title = None;
        }
    }
    if settings.capture_level != super::settings::CaptureLevel::Intelligent
        || !settings.capture_fields.text
    {
        detail.text_excerpt = None;
    }
    minimize_session(&mut detail.session, settings);
    Ok(Some(detail))
}

/// The live status uses the same interval algebra, without a history scan
/// on every capture tick.
pub(super) async fn capture_coverage(
    store: &ActivityStore,
    from: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<stats::Coverage, StoreError> {
    let mut evidence = stats::Evidence::default();
    let mut gaps = Vec::new();
    db::capture_evidence(store, (from, now), now, &mut evidence, &mut gaps, i64::MAX).await?;
    Ok(stats::aggregate(
        (from, now),
        stats::Scope {
            sessions: &[],
            gaps: &gaps,
            evidence: &evidence,
            now,
            floor: from,
        },
        0,
    )
    .coverage)
}

pub async fn timeline_view(
    store: &ActivityStore,
    settings: &ActivitySettings,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<TimelineView, StoreError> {
    timeline_with_meetings(store, settings, from, to, now, &[]).await
}

fn minimize_session(session: &mut TimelineSessionDto, settings: &ActivitySettings) {
    let context = settings.capture_level >= super::settings::CaptureLevel::Contextual;
    if !context || !settings.capture_fields.title {
        session.window_title = None;
    } else {
        session.window_title = session.window_title.take().map(context::overview_label);
    }
    if session.context_kind == Some(ContextKind::Workspace) {
        session.context = session.context.take().map(context::overview_label);
    }
    if !context
        || match session.context_kind {
            Some(ContextKind::Domain) => !settings.capture_fields.url,
            Some(ContextKind::Workspace) => !settings.capture_fields.title,
            None => false,
        }
    {
        session.context_kind = None;
        session.context = None;
    }
}

pub(crate) async fn timeline_with_meetings(
    store: &ActivityStore,
    settings: &ActivitySettings,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
    meetings: &[Interval],
) -> Result<TimelineView, StoreError> {
    let reminder = blocks::settle(store, now).await?;
    let revision = store.data_revision().await?;
    let mut view = base_view(store, settings, from, to, now, meetings).await?;
    super::rules::project(
        store,
        settings,
        &mut view,
        reminder,
        &super::sources::Scope::new("installation"),
        &[],
    )
    .await?;
    if store.data_revision().await? != revision {
        return Err(std::io::Error::other("Activity changed").into());
    }
    Ok(view)
}

pub(crate) async fn base_view(
    store: &ActivityStore,
    settings: &ActivitySettings,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
    meetings: &[Interval],
) -> Result<TimelineView, StoreError> {
    base_layer(
        store,
        settings,
        (from, to),
        now,
        meetings,
        Layer::Structured,
        agent_tools::pages::Cut::LIVE,
    )
    .await
}

pub(crate) async fn summary_view(
    store: &ActivityStore,
    settings: &ActivitySettings,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
    layer: Layer,
) -> Result<TimelineView, StoreError> {
    let mut view = base_layer(
        store,
        settings,
        (from, to),
        now,
        &[],
        layer,
        agent_tools::pages::Cut::LIVE,
    )
    .await?;
    super::rules::project(
        store,
        settings,
        &mut view,
        false,
        &super::sources::Scope::new("installation"),
        &[],
    )
    .await?;
    Ok(view)
}

pub(crate) async fn base_layer(
    store: &ActivityStore,
    settings: &ActivitySettings,
    (from, to): Interval,
    now: DateTime<Utc>,
    meetings: &[Interval],
    layer: Layer,
    cut: agent_tools::pages::Cut,
) -> Result<TimelineView, StoreError> {
    let floor = settings.floor(layer, now);
    let detail = retention_floor(settings, now).max(floor);
    let range = (from.max(floor), to.min(now));
    let mut sessions = Vec::new();
    let mut gaps = Vec::new();
    let mut evidence = stats::Evidence::default();
    let cursor = store.processing_cursor(TIMELINE_CONSUMER).await?;
    if range.0 < range.1 {
        use sqlx::row::Row;
        for row in sqlx::query::query(
            "SELECT start_ms,end_ms FROM retained_spans WHERE policy=? AND end_ms>? AND start_ms<?",
        )
        .bind(settings.evidence_policy())
        .bind(range.0.timestamp_millis())
        .bind(range.1.timestamp_millis())
        .fetch_all(store.pool())
        .await?
        {
            evidence.minimized.push((row.get(0), row.get(1)));
        }
        for row in sqlx::query::query(
            "SELECT start_ms,end_ms FROM activity_removals WHERE end_ms>? AND start_ms<?",
        )
        .bind(range.0.timestamp_millis())
        .bind(range.1.timestamp_millis())
        .fetch_all(store.pool())
        .await?
        {
            evidence.excluded.push((row.get(0), row.get(1)));
        }
        // Older or non-browser sessions can have a URL but no domain.
        // Do not apply historical edits to a now-excluded window.
        let mut excluded_ids = std::collections::HashSet::new();
        if !settings.ignored_domains.is_empty() {
            let windows = sqlx::query::query(
                "SELECT DISTINCT w.session_id,w.browser_url FROM timeline_sessions s
                 JOIN timeline_session_windows w ON w.session_id=s.id
                 WHERE s.started_at<? AND s.ended_at>? AND w.browser_url<>''",
            )
            .bind(timestamp(range.1))
            .bind(timestamp(range.0))
            .fetch_all(store.pool())
            .await?;
            for row in windows {
                if url_matches_domains(row.get(1), &settings.ignored_domains) {
                    excluded_ids.insert(row.get::<i64, _>(0));
                }
            }
        }
        for mut session in db::sessions_through(store, range.0, range.1, cut).await? {
            let domain = (session.context_kind == Some(ContextKind::Domain))
                .then_some(session.context.as_deref())
                .flatten();
            if excluded_ids.contains(&session.id)
                || session_excluded(
                    &session.app_name,
                    session.bundle_id.as_deref(),
                    domain,
                    None,
                    settings,
                )
            {
                if let Some(run) = stats::span(&session.started_at, &session.ended_at) {
                    evidence.excluded.push(run);
                }
                continue;
            }
            if parse_time(&session.started_at).map_or(true, |a| a < detail) {
                if let Some(span) = stats::span(&session.started_at, &session.ended_at) {
                    evidence.minimized.push(span);
                }
                continue;
            }
            session.duration_ms =
                stats::clipped_ms(&session.started_at, &session.ended_at, range.0, range.1);
            session.started_at = session.started_at.max(timestamp(range.0));
            session.ended_at = session.ended_at.min(timestamp(range.1));
            minimize_session(&mut session, settings);
            sessions.push(session);
        }
        gaps = db::gaps_between(store, range.0, range.1).await?;
        gaps.retain(|g| g.id <= cut.gaps);
        if let Some(gap) = ongoing_gap(store, now).await? {
            if gap.started_at < timestamp(range.1) && gap.ended_at > timestamp(range.0) {
                gaps.push(gap);
            }
        }
        db::capture_evidence(store, range, now, &mut evidence, &mut gaps, cut.capture).await?;
        evidence.imported = super::exchange::batches::visible(
            store,
            settings,
            (
                range.0.max(detail).timestamp_millis(),
                range.1.timestamp_millis(),
            ),
        )
        .await?;
        let live = (range.0.max(detail), range.1);
        if live.0 < live.1 {
            db::presence(
                store,
                live,
                now,
                settings.inactivity_minutes,
                cursor.last_frame_id.min(cut.frames),
                cut.inputs,
                &mut evidence,
            )
            .await?;
            // A qualified, continuously sampled view can be read before the next
            // interaction. Do not advance the persisted useful-frame cursor or
            // bridge an interruption to make that provisional estimate.
            if let Some(active) = sessions.iter_mut().find(|s| s.active) {
                if let Some((a, b)) = stats::span(&active.started_at, &active.ended_at) {
                    let mut through = b;
                    for (lo, hi) in stats::union(
                        [evidence.reading.clone(), evidence.supervision.clone()].concat(),
                    ) {
                        if lo <= through && through < hi && lo >= a {
                            through = hi.min(range.1.timestamp_millis());
                        }
                    }
                    if through > b {
                        if let Some(end) = DateTime::from_timestamp_millis(through) {
                            active.ended_at = timestamp(end);
                            active.duration_ms = through - a;
                        }
                    }
                }
            }
            db::parallel_evidence(store, settings, live, cut.parallel, &mut evidence).await?;
            evidence.meetings = meetings
                .iter()
                .map(|(a, b)| (a.max(&detail).timestamp_millis(), b.timestamp_millis()))
                .collect();
        }
    }
    let report = stats::aggregate(
        (from, to),
        stats::Scope {
            sessions: &sessions,
            gaps: &gaps,
            evidence: &evidence,
            now,
            floor,
        },
        cursor.last_frame_id.min(cut.frames),
    );
    gaps.retain(|g| parse_time(&g.started_at).is_some_and(|start| start >= detail));
    Ok(TimelineView {
        evidence_floor: detail,
        sessions,
        gaps,
        stats: report.stats.clone(),
        report,
    })
}

/// The gap going on now, when the timeline is caught up with capture (with a
/// backlog, the last useful frame is not the latest activity).
pub(crate) async fn ongoing_gap(
    store: &ActivityStore,
    now: DateTime<Utc>,
) -> Result<Option<TimelineGapDto>, StoreError> {
    let cursor = store.processing_cursor(TIMELINE_CONSUMER).await?;
    if store.latest_frame_at().await? != cursor.last_frame_at {
        return Ok(None);
    }
    let state = db::load_state(store).await?;
    let Some(last_useful) = state.builder.last_useful_at.or(state.builder.locked_since) else {
        return Ok(None);
    };
    let pauses = etl::pause_spans(store, last_useful, now).await?;
    Ok(
        builder::ongoing_gap(&state.builder, now, &pauses).map(|gap| TimelineGapDto {
            id: 0,
            started_at: timestamp(gap.started_at),
            ended_at: timestamp(gap.ended_at),
            duration_ms: (gap.ended_at - gap.started_at).num_milliseconds(),
            kind: gap.kind,
            pause_reason: gap.pause_reason,
            ongoing: true,
        }),
    )
}

/// Ranked FTS rows are paged through until `limit` rows pass the current
/// exclusions (app, the session's domain, the document's URL) or the matches
/// run out, so newly excluded top matches never starve the allowed ones.
pub async fn search_view(
    store: &ActivityStore,
    settings: &ActivitySettings,
    query: &str,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    limit: u32,
    now: DateTime<Utc>,
) -> Result<Vec<TimelineSearchResultDto>, StoreError> {
    search_at(
        store,
        settings,
        query,
        (from, to),
        limit,
        now,
        agent_tools::pages::Cut::LIVE,
    )
    .await
}
pub(crate) async fn search_at(
    store: &ActivityStore,
    settings: &ActivitySettings,
    query: &str,
    (from, to): (Option<DateTime<Utc>>, Option<DateTime<Utc>>),
    limit: u32,
    now: DateTime<Utc>,
    cut: agent_tools::pages::Cut,
) -> Result<Vec<TimelineSearchResultDto>, StoreError> {
    let floor = retention_floor(settings, now);
    let from = from.map_or(floor, |from| from.max(floor));
    let to = to.unwrap_or(now + Duration::days(1));
    if settings.capture_level != super::settings::CaptureLevel::Intelligent
        || !settings.capture_fields.text
        || !settings.capture_fields.title
        || !settings.capture_fields.url
    {
        return Ok(vec![]);
    }
    if to <= from || limit == 0 {
        return Ok(Vec::new());
    }
    let page = limit.saturating_mul(3).clamp(SEARCH_PAGE_MIN, 300);
    let mut results = Vec::new();
    let mut offset = 0u32;
    loop {
        let rows = db::search_retained(store, query, (from, to), page, offset, floor, cut).await?;
        let fetched = rows.len();
        for row in rows {
            let excluded = session_excluded(
                &row.app_name,
                row.bundle_id.as_deref(),
                row.session_domain.as_deref(),
                row.browser_url.as_deref(),
                settings,
            );
            if !excluded {
                results.push(row);
                if results.len() == limit as usize {
                    return Ok(results);
                }
            }
        }
        if fetched < page as usize {
            return Ok(results);
        }
        offset = offset.saturating_add(page);
    }
}

fn parse_request_time(value: &str, field: &str) -> Result<DateTime<Utc>, AppError> {
    parse_time(value).ok_or_else(|| {
        AppError::new(
            "activity_timeline_invalid_range",
            format!("`{field}` must be an RFC 3339 timestamp"),
        )
    })
}

/// How the timeline can be read right now.
pub(crate) enum StoreAccess {
    Open(ActivityStore),
    /// Capture is on but its database is not open yet: an empty, ready view.
    Empty,
    Unavailable(Availability, Option<String>),
}

pub(crate) async fn store_access(runtime: &ActivityRuntime) -> StoreAccess {
    if let Some(store) = runtime.shared.store() {
        return StoreAccess::Open(store);
    }
    let settings = runtime.shared.settings();
    if !runtime.db_path.exists() {
        return if settings.enabled {
            StoreAccess::Empty
        } else {
            StoreAccess::Unavailable(Availability::NeverEnabled, None)
        };
    }
    if settings.enabled {
        // The capture thread owns opening while capture is on.
        return match runtime.shared.state() {
            CaptureState::KeyMissing => StoreAccess::Unavailable(Availability::KeyMissing, None),
            CaptureState::Error { message } => {
                StoreAccess::Unavailable(Availability::Error, Some(message))
            }
            _ => StoreAccess::Empty,
        };
    }
    // Capture is off but history exists: open it read-mostly for the view.
    match ActivityStore::open(&runtime.db_path, runtime.keys.as_ref()).await {
        Ok(store) => {
            runtime
                .shared
                .replace_store(Some(store.clone()), StoreStatus::Ready);
            StoreAccess::Open(store)
        }
        Err(StoreError::KeyMissing | StoreError::KeyRejected) => {
            StoreAccess::Unavailable(Availability::KeyMissing, None)
        }
        Err(error) => StoreAccess::Unavailable(Availability::Error, Some(error.to_string())),
    }
}

/// Recording intervals from the main database that end at or after `since`:
/// the categorizer's evidence of meeting audio.
async fn meeting_intervals(app: &AppHandle, since: DateTime<Utc>) -> Vec<Interval> {
    let Ok(repositories) = crate::commands::repositories(app).await else {
        return Vec::new();
    };
    recorded_meetings(
        &repositories.pool,
        &crate::commands::active_profile(app),
        since,
        Utc::now(),
    )
    .await
}

pub(crate) async fn recorded_meetings(
    pool: &sqlx_sqlite::SqlitePool,
    profile: &str,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Vec<Interval> {
    // `recording_sessions` stores RFC 3339 UTC with milliseconds.
    let since_text = since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let rows = sqlx::query::query(
        "SELECT r.started_at,r.ended_at FROM recording_sessions r JOIN notes n ON n.id=r.note_id
         WHERE n.profile=? AND ((r.ended_at IS NULL AND r.status='recording') OR r.ended_at >= ?)",
    )
    .bind(profile)
    .bind(since_text)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            use sqlx::row::Row;
            let start = parse_time(row.try_get::<&str, _>(0).ok()?)?;
            let end = row
                .try_get::<Option<&str>, _>(1)
                .ok()
                .flatten()
                .and_then(parse_time)
                .unwrap_or(now);
            (end >= since).then_some((start, end))
        })
        .collect()
}

/// The earliest moment a pass can touch: the open session's start or the
/// first unprocessed frame, whichever is older (a first build after the
/// migration starts at the oldest retained frame). Recordings ending before
/// it cannot overlap any session the pass writes.
async fn meeting_window_start(
    store: &ActivityStore,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, StoreError> {
    let open_started = db::load_state(store)
        .await?
        .builder
        .open
        .map(|open| open.started_at);
    let cursor = store.processing_cursor(TIMELINE_CONSUMER).await?;
    let first_unprocessed = store
        .frames_after(cursor.last_frame_id, 1)
        .await?
        .first()
        .and_then(|frame| parse_time(&frame.captured_at));
    Ok([open_started, first_unprocessed]
        .into_iter()
        .flatten()
        .fold(now, DateTime::min))
}

enum PassKind {
    BeforeRead,
    Background,
}

impl PassKind {
    fn should_notify(&self, changed: bool) -> bool {
        matches!(self, Self::Background) && changed
    }
}

/// One bounded pass under `PASS_LOCK`. A read must not trigger another read
/// through the frontend's timeline listener.
async fn pass_locked(
    app: &AppHandle,
    store: &ActivityStore,
    kind: PassKind,
) -> Result<etl::PassReport, StoreError> {
    let now = Utc::now();
    let meetings = meeting_intervals(app, meeting_window_start(store, now).await?).await;
    let max_frames = match kind {
        PassKind::BeforeRead => FOREGROUND_FRAMES,
        PassKind::Background => BACKGROUND_FRAMES,
    };
    let report = etl::run_pass_bounded(store, now, &meetings, max_frames).await?;
    if kind.should_notify(report.changed) {
        let _ = app.emit(TIMELINE_EVENT, serde_json::json!({ "changed": true }));
    }
    Ok(report)
}

/// Before a read: a bounded pass, skipped when another pass is running (the
/// read then answers from what is already built instead of waiting).
pub async fn refresh_before_read(app: &AppHandle, store: &ActivityStore) {
    let Ok(_guard) = PASS_LOCK.try_lock() else {
        return;
    };
    if let Err(error) = pass_locked(app, store, PassKind::BeforeRead).await {
        tracing::warn!(%error, "activity timeline pass failed before a read");
    }
}

/// Background loop: while a backlog remains, passes of `BACKGROUND_FRAMES`
/// back to back (releasing the lock between them); once caught up, a pass
/// every 30 s while the store is open, so the cursor (and with it retention)
/// keeps moving without the view open. In development builds, a fixture named
/// by `CLOVY_ACTIVITY_DEBUG_IMPORT` is imported once the store is first open
/// (`debug_import`).
pub fn start(app: AppHandle, shared: Arc<ActivityShared>, data_dir: PathBuf) {
    tauri::async_runtime::spawn(async move {
        let mut fixture = cfg!(debug_assertions)
            .then(|| std::env::var_os(debug_import::DEBUG_IMPORT_ENV))
            .flatten()
            .map(PathBuf::from);
        loop {
            let mut backlog = false;
            if let Some(store) = shared.store() {
                if let Some(path) = fixture.take() {
                    match debug_import::import_file(&store, &path, &data_dir).await {
                        Ok(frames) => tracing::info!(frames, "activity debug fixture imported"),
                        Err(error) => tracing::warn!(%error, "activity debug fixture failed"),
                    }
                }
                let result = {
                    let _guard = PASS_LOCK.lock().await;
                    pass_locked(&app, &store, PassKind::Background).await
                };
                if let Err(error) = blocks::settle(&store, Utc::now()).await {
                    tracing::warn!(%error,"intentional session update failed");
                }
                match result {
                    Ok(report) => backlog = !report.caught_up,
                    Err(error) => tracing::warn!(%error, "activity timeline pass failed"),
                }
            }
            if backlog {
                tokio::time::sleep(StdDuration::from_millis(100)).await;
            } else {
                tokio::time::sleep(PASS_INTERVAL).await;
            }
        }
    });
}

fn runtime_of<'a>(state: &'a State<'_, ActivityState>) -> Option<&'a ActivityRuntime> {
    state.0.as_ref()
}

fn empty_timeline(
    availability: Availability,
    message: Option<String>,
    capture_enabled: bool,
) -> ActivityTimelineDto {
    ActivityTimelineDto {
        availability,
        message,
        capture_enabled,
        sessions: Vec::new(),
        gaps: Vec::new(),
        stats: TimelineStatsDto::default(),
        report: None,
    }
}

/// The "Today" view's read path: sessions, gaps, and stats overlapping
/// `[from, to)`, after a fresh pass.
#[tauri::command]
pub async fn activity_timeline(
    app: AppHandle,
    state: State<'_, ActivityState>,
    request: TimelineRangeRequest,
) -> Result<ActivityTimelineDto, AppError> {
    let from = parse_request_time(&request.from, "from")?;
    let to = parse_request_time(&request.to, "to")?;
    let Some(runtime) = runtime_of(&state) else {
        return Ok(empty_timeline(Availability::Unsupported, None, false));
    };
    let settings = runtime.shared.settings();
    let store = match store_access(runtime).await {
        StoreAccess::Open(store) => store,
        StoreAccess::Empty => {
            return Ok(empty_timeline(Availability::Ready, None, settings.enabled))
        }
        StoreAccess::Unavailable(availability, message) => {
            return Ok(empty_timeline(availability, message, settings.enabled))
        }
    };
    refresh_before_read(&app, &store).await;
    let now = Utc::now();
    let profile = crate::commands::active_profile(&app);
    let meetings = meeting_intervals(&app, from.max(retention_floor(&settings, now))).await;
    match timeline_with_meetings(&store, &settings, from, to, now, &meetings).await {
        Ok(_)
            if settings != runtime.shared.settings()
                || profile != crate::commands::active_profile(&app) =>
        {
            Ok(empty_timeline(
                Availability::Ready,
                None,
                runtime.shared.settings().enabled,
            ))
        }
        Ok(view) => Ok(ActivityTimelineDto {
            availability: Availability::Ready,
            message: None,
            capture_enabled: settings.enabled,
            sessions: view.sessions,
            gaps: view.gaps,
            stats: view.stats,
            report: Some(view.report),
        }),
        Err(error) => Ok(empty_timeline(
            Availability::Error,
            Some(error.to_string()),
            settings.enabled,
        )),
    }
}

#[tauri::command]
pub async fn activity_timeline_session(
    state: State<'_, ActivityState>,
    request: TimelineSessionRequest,
) -> Result<TimelineSessionDetailDto, AppError> {
    let missing = || {
        AppError::new(
            "activity_session_not_found",
            "This session is no longer in the activity history.",
        )
    };
    let runtime = runtime_of(&state).ok_or_else(missing)?;
    let StoreAccess::Open(store) = store_access(runtime).await else {
        return Err(missing());
    };
    let settings = runtime.shared.settings();
    let revision = store.data_revision().await.map_err(|_| missing())?;
    let detail = visible_session_detail(&store, &settings, request.id, Utc::now())
        .await
        .map_err(|error| AppError::new("activity_session_failed", error.to_string()))?;
    if store.data_revision().await.ok() != Some(revision) {
        return Err(missing());
    }
    detail
        .filter(|_| settings == runtime.shared.settings())
        .ok_or_else(missing)
}

#[tauri::command]
pub async fn activity_timeline_search(
    app: AppHandle,
    state: State<'_, ActivityState>,
    request: TimelineSearchRequest,
) -> Result<ActivityTimelineSearchDto, AppError> {
    let from = request
        .from
        .as_deref()
        .map(|value| parse_request_time(value, "from"))
        .transpose()?;
    let to = request
        .to
        .as_deref()
        .map(|value| parse_request_time(value, "to"))
        .transpose()?;
    let limit = request
        .limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);
    let Some(runtime) = runtime_of(&state) else {
        return Ok(ActivityTimelineSearchDto {
            availability: Availability::Unsupported,
            results: Vec::new(),
        });
    };
    let store = match store_access(runtime).await {
        StoreAccess::Open(store) => store,
        StoreAccess::Empty => {
            return Ok(ActivityTimelineSearchDto {
                availability: Availability::Ready,
                results: Vec::new(),
            })
        }
        StoreAccess::Unavailable(availability, _) => {
            return Ok(ActivityTimelineSearchDto {
                availability,
                results: Vec::new(),
            })
        }
    };
    refresh_before_read(&app, &store).await;
    let settings = runtime.shared.settings();
    let revision = store
        .data_revision()
        .await
        .map_err(|e| AppError::new("activity_search_failed", e.to_string()))?;
    let mut results = search_view(
        &store,
        &settings,
        &request.query,
        from,
        to,
        limit,
        Utc::now(),
    )
    .await
    .map_err(|error| AppError::new("activity_search_failed", error.to_string()))?;
    if runtime.shared.settings() != settings || store.data_revision().await.ok() != Some(revision) {
        results.clear()
    }
    Ok(ActivityTimelineSearchDto {
        availability: Availability::Ready,
        results,
    })
}

/// Whether capture is on: activity tools (agent and MCP server) exist only
/// then.
pub(crate) fn capture_enabled(app: &AppHandle) -> bool {
    app.state::<ActivityState>()
        .0
        .as_ref()
        .is_some_and(|runtime| runtime.shared.settings().enabled)
}

/// Agent catalog entries: present only while capture is enabled.
pub fn agent_tool_descriptors(app: &AppHandle) -> Vec<Value> {
    agent_tools::descriptors(capture_enabled(app))
}

/// The open store and the current settings for a tool call (agent or MCP
/// server), without forcing a write pass. Refuses while capture is off.
pub(crate) async fn store_for_tools(
    app: &AppHandle,
) -> Result<(ActivityStore, ActivitySettings), AppError> {
    let state = app.state::<ActivityState>();
    let runtime = state
        .0
        .as_ref()
        .filter(|runtime| runtime.shared.settings().enabled)
        .ok_or_else(|| {
            AppError::new(
                "activity_capture_off",
                "Activity capture is off. The user can turn it on in Settings, Activity.",
            )
        })?;
    let StoreAccess::Open(store) = store_access(runtime).await else {
        return Err(AppError::new(
            "activity_database_closed",
            "The activity history is not available right now.",
        ));
    };
    // MCP is read-only. The background ETL owns materialization.
    let settings = runtime.shared.settings();
    if !settings.enabled {
        return Err(AppError::new(
            "activity_capture_off",
            "Activity capture is off.",
        ));
    }
    Ok((store, settings))
}

/// Agent dispatch for `search_activity` / `get_activity_timeline`.
pub async fn dispatch_agent_tool(
    app: &AppHandle,
    name: &str,
    arguments: &Value,
) -> Result<Value, AppError> {
    let (store, settings) = store_for_tools(app).await?;
    agent_tools::dispatch(&store, &settings, name, arguments, Utc::now())
        .await
        .unwrap_or_else(|| {
            Err(AppError::new(
                "agent_tool_unknown",
                format!("Unknown activity tool `{name}`."),
            ))
        })
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::activity::key::MemoryKeyStore;
    use crate::activity::store::{NewFrame, PauseReason, TextSource, ACTIVITY_DB_FILE};
    use builder::GapKind;
    use chrono::TimeZone;

    #[test]
    fn only_changed_background_passes_notify_timeline_listeners() {
        assert!(PassKind::Background.should_notify(true));
        assert!(!PassKind::Background.should_notify(false));
        assert!(!PassKind::BeforeRead.should_notify(true));
        assert!(!PassKind::BeforeRead.should_notify(false));
    }

    fn at(hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 1, hour, minute, second)
            .unwrap()
    }

    async fn open_store() -> (tempfile::TempDir, ActivityStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ActivityStore::open(
            &dir.path().join(ACTIVITY_DB_FILE),
            &MemoryKeyStore::default(),
        )
        .await
        .unwrap();
        (dir, store)
    }

    async fn frame(
        store: &ActivityStore,
        when: DateTime<Utc>,
        app: &str,
        title: &str,
        url: Option<&str>,
        text: &str,
    ) {
        store
            .insert_frame(&NewFrame {
                captured_at: when,
                app_name: app.into(),
                bundle_id: None,
                window_title: Some(title.into()),
                browser_url: url.map(str::to_string),
                text_source: TextSource::Accessibility,
                text: Some(text.into()),
                input_idle_ms: None,
            })
            .await
            .unwrap();
    }

    fn settings() -> ActivitySettings {
        ActivitySettings {
            enabled: true,
            ..ActivitySettings::default()
        }
    }

    /// The one detail path (the "Today" view's command and the MCP server):
    /// past retention or excluded it is gone, and a window on an excluded
    /// URL takes the text excerpt with it.
    #[tokio::test]
    async fn session_detail_applies_retention_and_url_exclusions() {
        let (_dir, store) = open_store().await;
        for second in 0..5 {
            frame(
                &store,
                at(9, 0, second * 2),
                "Notion",
                "Plan",
                None,
                "roadmap draft",
            )
            .await;
        }
        for second in 5..10 {
            let url = Some("https://bank.example/statement");
            frame(
                &store,
                at(9, 0, second * 2),
                "Notion",
                "Bank",
                url,
                "balance 42",
            )
            .await;
        }
        etl::run_pass(&store, at(9, 1, 0), &[]).await.unwrap();
        let id = timeline_view(&store, &settings(), at(0, 0, 0), at(23, 0, 0), at(9, 1, 0))
            .await
            .unwrap()
            .sessions[0]
            .id;
        let now = at(9, 1, 0);
        let shown = visible_session_detail(&store, &settings(), id, now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(shown.windows.len(), 2);
        assert!(shown.text_excerpt.is_some());

        let excluding = ActivitySettings {
            ignored_domains: vec!["bank.example".into()],
            ..settings()
        };
        let filtered = visible_session_detail(&store, &excluding, id, now)
            .await
            .unwrap()
            .unwrap();
        let titles: Vec<_> = filtered
            .windows
            .iter()
            .map(|window| window.window_title.as_deref())
            .collect();
        assert_eq!(titles, vec![Some("Plan")]);
        assert_eq!(filtered.text_excerpt, None);

        let ignoring_app = ActivitySettings {
            ignored_apps: vec!["Notion".into()],
            ..settings()
        };
        assert!(visible_session_detail(&store, &ignoring_app, id, now)
            .await
            .unwrap()
            .is_none());
        let later = now + Duration::days(i64::from(settings().retention_days) + 1);
        assert!(visible_session_detail(&store, &settings(), id, later)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn search_hides_text_of_a_session_whose_domain_is_now_ignored() {
        let (_dir, store) = open_store().await;
        // The tab's URL is unknown on the first frames (Chromium still building
        // its tree), then the session learns its domain without splitting.
        for second in 0..5 {
            frame(
                &store,
                at(9, 0, second * 2),
                "Firefox",
                "Bank",
                None,
                &format!("wombat balance {second}"),
            )
            .await;
        }
        for second in 5..10 {
            frame(
                &store,
                at(9, 0, second * 2),
                "Firefox",
                "Bank",
                Some("https://bank.example/"),
                &format!("statement {second}"),
            )
            .await;
        }
        etl::run_pass(&store, at(9, 1, 0), &[]).await.unwrap();
        let mut excluding = settings();
        assert_eq!(
            search_view(&store, &excluding, "wombat", None, None, 10, at(9, 1, 0))
                .await
                .unwrap()
                .len(),
            1,
            "found while the domain is allowed"
        );
        excluding.ignored_domains = vec!["bank.example".into()];
        let view = timeline_view(&store, &excluding, at(0, 0, 0), at(23, 0, 0), at(9, 1, 0))
            .await
            .unwrap();
        assert!(view.sessions.is_empty());
        let hits = search_view(&store, &excluding, "wombat", None, None, 10, at(9, 1, 0))
            .await
            .unwrap();
        assert!(
            hits.is_empty(),
            "the URL-less first document leaked: {hits:?}"
        );
    }

    #[tokio::test]
    async fn search_keeps_paging_past_excluded_top_matches() {
        let (_dir, store) = open_store().await;
        // 120 short, dense matches in an app that becomes ignored rank above
        // the single allowed match in a long document.
        for index in 0..120 {
            frame(
                &store,
                at(10, 0, 0) + Duration::seconds(index * 2),
                "Vault",
                &format!("entry {index}"),
                None,
                "wombat wombat wombat",
            )
            .await;
        }
        let filler = "lorem ipsum dolor sit amet ".repeat(40);
        frame(
            &store,
            at(10, 5, 0),
            "Notes",
            "Draft",
            None,
            &format!("{filler} wombat {filler}"),
        )
        .await;
        etl::run_pass(&store, at(10, 5, 10), &[]).await.unwrap();
        let mut excluding = settings();
        excluding.ignored_apps = vec!["Vault".into()];
        let hits = search_view(&store, &excluding, "wombat", None, None, 1, at(10, 6, 0))
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].app_name, "Notes");
    }

    #[tokio::test]
    async fn an_unchanged_screen_shows_an_ongoing_idle_gap_before_activity_resumes() {
        let (_dir, store) = open_store().await;
        for index in 0..30 {
            frame(
                &store,
                at(9, 0, 0) + Duration::seconds(index * 2),
                "Preview",
                "doc.pdf",
                None,
                &format!("page {index}"),
            )
            .await;
        }
        // Ten more minutes of the same window and text, no input.
        for index in 1..=300 {
            frame(
                &store,
                at(9, 1, 0) + Duration::seconds(index * 2),
                "Preview",
                "doc.pdf",
                None,
                "page 29",
            )
            .await;
        }
        let now = at(9, 11, 5);
        etl::run_pass(&store, now, &[]).await.unwrap();
        let view = timeline_view(&store, &settings(), at(0, 0, 0), at(23, 0, 0), now)
            .await
            .unwrap();
        assert_eq!(view.gaps.len(), 1);
        let gap = &view.gaps[0];
        assert!(gap.ongoing);
        assert_eq!(gap.kind, GapKind::Idle);
        assert_eq!(gap.started_at, timestamp(at(9, 1, 0)));
        assert_eq!(gap.ended_at, timestamp(now));
        assert_eq!(view.stats.idle_ms, (now - at(9, 1, 0)).num_milliseconds());
        assert_eq!(view.stats.focused_ms, 60_000);

        // Activity resumes: the stored gap replaces the synthesized one.
        frame(&store, at(9, 12, 0), "Preview", "doc.pdf", None, "page 30").await;
        etl::run_pass(&store, at(9, 12, 1), &[]).await.unwrap();
        let view = timeline_view(&store, &settings(), at(0, 0, 0), at(23, 0, 0), at(9, 12, 1))
            .await
            .unwrap();
        assert_eq!(view.gaps.len(), 1);
        assert!(!view.gaps[0].ongoing);
        assert_eq!(view.gaps[0].ended_at, timestamp(at(9, 12, 0)));
    }

    #[tokio::test]
    async fn an_open_manual_pause_is_separate_from_away() {
        let (_dir, store) = open_store().await;
        for index in 0..10 {
            frame(
                &store,
                at(14, 0, 0) + Duration::seconds(index * 2),
                "Zed",
                "p \u{2014} a.rs",
                None,
                &format!("fn {index}"),
            )
            .await;
        }
        store
            .open_pause(PauseReason::Manual, at(14, 0, 25))
            .await
            .unwrap();
        let now = at(14, 30, 0);
        etl::run_pass(&store, now, &[]).await.unwrap();
        let view = timeline_view(&store, &settings(), at(0, 0, 0), at(23, 0, 0), now)
            .await
            .unwrap();
        let gap = view.gaps.last().expect("ongoing gap");
        assert!(gap.ongoing);
        assert_eq!(gap.kind, GapKind::Paused);
        assert_eq!(gap.pause_reason, Some(PauseReason::Manual));
        assert_eq!(view.stats.away_ms, 0);
        assert_eq!(
            view.report.coverage.paused_ms,
            (now - at(14, 0, 25)).num_milliseconds()
        );
    }

    #[tokio::test]
    async fn meeting_evidence_window_starts_at_the_oldest_unprocessed_frame() {
        let (_dir, store) = open_store().await;
        let now = at(12, 0, 0);
        let old = now - Duration::days(20);
        frame(&store, old, "Slack", "huddle", None, "huddle").await;
        frame(
            &store,
            now - Duration::hours(1),
            "Slack",
            "general",
            None,
            "hi",
        )
        .await;
        assert_eq!(meeting_window_start(&store, now).await.unwrap(), old);

        etl::run_pass(&store, now, &[]).await.unwrap();
        frame(
            &store,
            now + Duration::minutes(1),
            "Slack",
            "general",
            None,
            "hello",
        )
        .await;
        // Processed history no longer widens the window: it starts at the
        // only unprocessed frame (the earlier session was closed by expiry).
        assert_eq!(
            meeting_window_start(&store, now + Duration::minutes(2))
                .await
                .unwrap(),
            now + Duration::minutes(1)
        );
    }
    #[tokio::test]
    async fn precision_dynamic_screen_is_not_an_interaction_and_cursor_resume_is_stable() {
        let (_dir, store) = open_store().await;
        let start = at(9, 0, 0);
        let end = at(9, 12, 0);
        for i in 0..360 {
            store
                .insert_frame(&NewFrame {
                    captured_at: start + Duration::seconds(i * 2),
                    app_name: "Editor".into(),
                    bundle_id: None,
                    window_title: Some("Automatic response".into()),
                    browser_url: None,
                    text: Some(format!("diff {i}")),
                    text_source: TextSource::Accessibility,
                    input_idle_ms: Some(i as u64 * 2000),
                })
                .await
                .unwrap();
        }
        etl::run_pass_bounded(&store, end, &[], 133).await.unwrap();
        etl::run_pass(&store, end, &[]).await.unwrap();
        let view = timeline_view(&store, &settings(), start, end, end)
            .await
            .unwrap();
        assert_eq!(view.report.foreground_ms, 720_000);
        assert_eq!(view.report.interaction_ms, 0);
        assert_eq!(view.report.estimated_focus_ms, 0);
        assert_eq!(view.report.agent_ms, None);
        assert_eq!(view.report.unclassified_ms, 720_000);
        etl::run_pass(&store, end, &[]).await.unwrap();
        assert_eq!(
            view.report,
            timeline_view(&store, &settings(), start, end, end)
                .await
                .unwrap()
                .report
        );
    }

    #[tokio::test]
    async fn precision_static_document_needs_recent_input_for_estimated_reading() {
        let (_dir, store) = open_store().await;
        for i in 0..30 {
            store
                .insert_frame(&NewFrame {
                    captured_at: at(9, 0, i * 2),
                    app_name: "Preview".into(),
                    bundle_id: None,
                    window_title: Some("Guide.pdf".into()),
                    browser_url: None,
                    text: Some("Guide".into()),
                    text_source: TextSource::Accessibility,
                    input_idle_ms: Some(if i == 29 { 1000 } else { u64::from(i) * 2000 }),
                })
                .await
                .unwrap();
        }
        etl::run_pass(&store, at(9, 1, 0), &[]).await.unwrap();
        let view = timeline_view(&store, &settings(), at(9, 0, 0), at(9, 1, 0), at(9, 1, 0))
            .await
            .unwrap();
        assert_eq!(view.report.interaction_ms, 6_000);
        assert_eq!(view.report.reading_ms, 54_000);
        assert_eq!(view.report.estimated_focus_ms, 54_000);
    }
    #[tokio::test]
    async fn precision_ongoing_interruption_at_midnight_and_later_dictations() {
        use sqlx::query::query;
        let (_dir, store) = open_store().await;
        let start = at(0, 0, 0);
        let now = start + Duration::minutes(20);
        let prior = start.timestamp_millis() - 60_000;
        for reason in ["locked", "sleep", "permissions"] {
            query("DELETE FROM capture_intervals")
                .execute(store.pool())
                .await
                .unwrap();
            query("INSERT INTO capture_intervals VALUES(1,?,?,'local',?,NULL,0,0,?)")
                .bind(prior)
                .bind(prior)
                .bind(reason)
                .bind(prior)
                .execute(store.pool())
                .await
                .unwrap();
            let times = [start + Duration::minutes(3), start + Duration::minutes(12)];
            let before = timeline_view(&store, &settings(), start, now, now)
                .await
                .unwrap();
            // Point events in another source cannot close a screen interval.
            let points = sqlx_sqlite::SqlitePool::connect("sqlite::memory:")
                .await
                .unwrap();
            query("CREATE TABLE dictations(occurred_at TEXT)")
                .execute(&points)
                .await
                .unwrap();
            for when in times {
                query("INSERT INTO dictations VALUES(?)")
                    .bind(timestamp(when))
                    .execute(&points)
                    .await
                    .unwrap();
            }
            etl::run_pass(&store, now, &[]).await.unwrap();
            for statement in [
                "CREATE TABLE notes(id INTEGER PRIMARY KEY,profile TEXT)",
                "CREATE TABLE recording_sessions(note_id INTEGER,started_at TEXT,ended_at TEXT,status TEXT)",
                "INSERT INTO notes VALUES (1,'visible'),(2,'other')",
            ] { query(statement).execute(&points).await.unwrap(); }
            query("INSERT INTO recording_sessions VALUES(2,?,NULL,'recording')")
                .bind(timestamp(start))
                .execute(&points)
                .await
                .unwrap();
            let meetings = recorded_meetings(&points, "visible", start, now).await;
            assert!(meetings.is_empty());
            assert_eq!(
                recorded_meetings(&points, "other", start, now).await,
                vec![(start, now)]
            );
            let after = timeline_with_meetings(&store, &settings(), start, now, now, &meetings)
                .await
                .unwrap();
            assert_eq!(before.report, after.report);
            assert_eq!(after.gaps.len(), 1, "{reason}");
            assert!(after.gaps[0].ongoing);
            assert_eq!(after.stats.focused_ms + after.stats.idle_ms, 0);
            if reason == "permissions" {
                assert_eq!(after.stats.away_ms, 0);
                assert_eq!(after.report.coverage.failure_ms, 1_200_000);
                assert_eq!(after.report.coverage.eligible_ms, 1_200_000);
                assert_eq!(after.report.coverage.basic, Some(0.0));
            } else {
                assert_eq!(after.stats.away_ms, 1_200_000);
                assert_eq!(after.report.coverage.basic, None);
                assert_eq!(
                    after.gaps[0].kind,
                    if reason == "sleep" {
                        GapKind::Sleep
                    } else {
                        GapKind::Locked
                    }
                );
            }
        }
    }

    #[tokio::test]
    async fn precision_open_static_reading_and_supervision_require_context() {
        for (title, reading, supervision) in [
            ("Guide.pdf", 56_000, 0),
            ("Build progress", 0, 56_000),
            ("Blank", 0, 0),
        ] {
            let (_dir, store) = open_store().await;
            let start = at(9, 0, 0);
            for n in 0..30 {
                store
                    .insert_frame(&NewFrame {
                        captured_at: start + Duration::seconds(2 * n),
                        app_name: "Editor".into(),
                        bundle_id: None,
                        window_title: Some(title.into()),
                        browser_url: None,
                        text: Some("unchanged".into()),
                        text_source: TextSource::Accessibility,
                        input_idle_ms: Some(2000 * n as u64),
                    })
                    .await
                    .unwrap();
            }
            let end = at(9, 1, 0);
            etl::run_pass(&store, end, &[]).await.unwrap();
            let report = timeline_with_meetings(
                &store,
                &settings(),
                start,
                end,
                end,
                &[(start, at(9, 0, 2))],
            )
            .await
            .unwrap()
            .report;
            assert_eq!(report.meeting_ms, 2000);
            assert_eq!(report.interaction_ms, 4000);
            assert_eq!(
                (report.reading_ms, report.supervision_ms),
                (reading, supervision),
                "{title}"
            );
            assert_eq!(report.agent_ms, None);
        }
    }

    #[tokio::test]
    async fn precision_configurable_backdating_and_filtering_by_level() {
        let (_dir, store) = open_store().await;
        let start = at(8, 0, 0);
        let end = at(8, 2, 0);
        for n in 0..60 {
            store
                .insert_frame(&NewFrame {
                    captured_at: start + Duration::seconds(2 * n),
                    app_name: "Editor".into(),
                    bundle_id: None,
                    window_title: None,
                    browser_url: None,
                    text: Some(format!("auto {n}")),
                    text_source: TextSource::Accessibility,
                    input_idle_ms: Some((2000 * n as u64).saturating_sub(1500)),
                })
                .await
                .unwrap();
        }
        etl::run_pass(&store, end, &[]).await.unwrap();
        let mut s = settings();
        assert_eq!(
            timeline_view(&store, &s, start, end, end)
                .await
                .unwrap()
                .report
                .interaction_ms,
            6000
        );
        s.inactivity_minutes = 1;
        assert_eq!(
            timeline_view(&store, &s, start, end, end)
                .await
                .unwrap()
                .report
                .interaction_ms,
            1500
        );
        let m = start.timestamp_millis();
        for (i, level) in ["basic", "contextual", "intelligent"].iter().enumerate() {
            let a = m + i as i64 * 40_000;
            sqlx::query::query("INSERT INTO capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms) VALUES(?,?,'local','active',?,1,0,?)")
                .bind(a).bind(a+40_000).bind(*level).bind(a).execute(store.pool()).await.unwrap();
        }
        let c = timeline_view(&store, &s, start, end, end)
            .await
            .unwrap()
            .report
            .coverage;
        assert_eq!(
            (c.basic_ms, c.contextual_ms, c.content_ms),
            (120_000, 80_000, 40_000)
        );
        s.ignored_apps = vec!["Editor".into()];
        let hidden = timeline_view(&store, &s, start, end, end).await.unwrap();
        assert!(hidden.sessions.is_empty());
        assert_eq!(hidden.report.coverage.basic, None);
    }
}
