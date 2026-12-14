//! Content-free capture diagnostics. A completed cycle, a committed frame
//! and a timeline cursor are three different observations.
use super::{
    schedule::CaptureState,
    settings::CaptureLevel,
    store::{ActivityStore, StoreError},
};
use chrono::{DateTime, Local, Utc};
use serde::Serialize;
use sqlx::{query::query, row::Row};
use sqlx_sqlite::SqliteConnection;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub last_tick_at: Option<String>,
    pub last_stored_at: Option<String>,
    pub stored_unavailable: bool,
    pub processed_through: Option<String>,
    pub effective_level: Option<CaptureLevel>,
    pub reason: &'static str,
    pub coverage: Option<Coverage>,
    pub reduced_quality: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub eligible_ms: i64,
    pub basic_ms: i64,
    pub contextual_ms: i64,
    pub content_ms: i64,
}

pub struct Progress {
    pub snapshot: Snapshot,
    pub last_completed: Instant,
    pub expecting: bool,
    pub stalled: bool,
}

impl Progress {
    pub fn new(enabled: bool) -> Self {
        Self {
            snapshot: Snapshot::default(),
            last_completed: Instant::now(),
            expecting: enabled,
            stalled: false,
        }
    }

    pub fn check(&mut self, now: Instant, allowed: bool) -> bool {
        if !allowed || !self.expecting {
            self.last_completed = now;
            return false;
        }
        if self.stalled
            || now.saturating_duration_since(self.last_completed) < Duration::from_secs(60)
        {
            return false;
        }
        self.stalled = true;
        self.snapshot.reason = "stalled";
        self.snapshot.effective_level = None;
        self.snapshot.coverage = None;
        true
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Observation {
    pub reason: &'static str,
    pub level: Option<CaptureLevel>,
    pub content: bool,
    pub reduced: bool,
}

impl Observation {
    pub fn blocked(state: &CaptureState) -> Self {
        let reason = match state {
            CaptureState::Off => "off",
            CaptureState::Active => "unavailable",
            CaptureState::Locked => "locked",
            CaptureState::NeedsPermissions { .. } => "permissions",
            CaptureState::Paused { reason } => reason.as_str(),
            CaptureState::KeyMissing => "key",
            CaptureState::Error { message } if message == "key" => "key",
            CaptureState::Error { .. } => "storage",
        };
        Self {
            reason,
            level: None,
            content: false,
            reduced: false,
        }
    }
}

async fn insert(
    conn: &mut SqliteConnection,
    start: i64,
    end: i64,
    obs: Observation,
    clock: i64,
) -> Result<(), StoreError> {
    query("INSERT INTO capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms) VALUES (?,?,'local',?,?,?,?,?)")
        .bind(start).bind(end).bind(obs.reason).bind(obs.level.map(CaptureLevel::as_str)).bind(obs.content).bind(obs.reduced).bind(clock)
        .execute(conn).await?;
    Ok(())
}

/// Extend the previous confirmed state only to the next nearby observation.
/// A restart or an unobserved stretch closes at the last confirmation.
/// Never apply the current permission snapshot to the missing period.
pub async fn record(
    conn: &mut SqliteConnection,
    at: DateTime<Utc>,
    obs: Observation,
    discontinuity: Option<&str>,
    legacy: Option<i64>,
) -> Result<(), StoreError> {
    let now = at.timestamp_millis();
    let last=query("SELECT id,end_ms,reason,level,content,reduced FROM capture_intervals ORDER BY id DESC LIMIT 1")
        .fetch_optional(&mut *conn).await?;
    let previous = last.as_ref().map(|r| r.get::<i64, _>(1)).or(legacy);
    if let Some(end) = previous {
        if now < end {
            // Do not duplicate already covered wall time after a clock correction.
            if last
                .as_ref()
                .is_some_and(|row| row.get::<&str, _>(2) != "clock")
            {
                insert(
                    conn,
                    end,
                    end,
                    Observation {
                        reason: "clock",
                        level: None,
                        content: false,
                        reduced: true,
                    },
                    now,
                )
                .await?;
            }
            return Ok(());
        }
        let blocked = last.as_ref().is_some_and(|row| {
            matches!(row.get::<&str, _>(2), "locked" | "sleep" | "manual" | "off")
        });
        if discontinuity.is_some() || (now - end > 4000 && !blocked) || last.is_none() {
            if now > end {
                let reason = match discontinuity {
                    Some("stalled") => "stalled",
                    Some("storage") => "storage",
                    _ => "unknown",
                };
                insert(
                    conn,
                    end,
                    now,
                    Observation {
                        reason,
                        level: None,
                        content: false,
                        reduced: obs.reduced,
                    },
                    now,
                )
                .await?;
            }
        } else if let Some(row) = last {
            query("UPDATE capture_intervals SET end_ms=?,clock_ms=? WHERE id=?")
                .bind(now)
                .bind(now)
                .bind(row.get::<i64, _>(0))
                .execute(&mut *conn)
                .await?;
            if row.get::<&str, _>(2) == obs.reason
                && row.get::<Option<&str>, _>(3) == obs.level.map(CaptureLevel::as_str)
                && row.get::<bool, _>(4) == obs.content
                && row.get::<bool, _>(5) == obs.reduced
            {
                return Ok(());
            }
        }
    }
    insert(conn, now, now, obs, now).await
}

pub async fn today(store: &ActivityStore, at: DateTime<Utc>) -> Result<Coverage, StoreError> {
    let date = at.with_timezone(&Local).date_naive();
    let start = date
        .and_time(chrono::NaiveTime::MIN)
        .and_local_timezone(Local)
        .earliest()
        .unwrap_or_else(|| at.with_timezone(&Local))
        .with_timezone(&Utc);
    let c = super::timeline::capture_coverage(store, start, at).await?;
    Ok(Coverage {
        eligible_ms: c.eligible_ms,
        basic_ms: c.basic_ms,
        contextual_ms: c.contextual_ms,
        content_ms: c.content_ms,
    })
}

fn transient_io(err: &std::io::Error) -> bool {
    #[cfg(unix)]
    let full = err.raw_os_error() == Some(libc::ENOSPC);
    #[cfg(windows)]
    let full = matches!(err.raw_os_error(), Some(39 | 112));
    #[cfg(not(any(windows, unix)))]
    let full = false;
    full || matches!(
        err.kind(),
        std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
    )
}

#[derive(Default)]
pub struct Retry {
    pub failed: bool,
    pub due: Option<DateTime<Utc>>,
    failures: usize,
}
impl Retry {
    pub fn fail(&mut self, error: &StoreError, now: DateTime<Utc>) {
        let transient = match error {
            StoreError::Sql(sqlx::Error::PoolClosed | sqlx::Error::PoolTimedOut) => true,
            StoreError::Sql(sqlx::Error::Database(db)) => db
                .code()
                .and_then(|s| s.parse::<u32>().ok())
                .is_some_and(|code| matches!(code & 255, 5 | 6 | 10 | 13)),
            StoreError::Io(err) | StoreError::Sql(sqlx::Error::Io(err)) => transient_io(err),
            _ => false,
        };
        self.failed = true;
        self.due = transient
            .then(|| now + chrono::Duration::seconds([2, 5, 15, 60][self.failures.min(3)]));
        self.failures = self.failures.saturating_add(1);
    }
}
