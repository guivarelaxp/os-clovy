//! Objective blocks are a projection of disjoint foreground pieces. Neither an
//! interruption nor the envelope of an intentional session owns clock time.
use crate::activity::{
    attribution::{Attribution, Confidence},
    sources::Source,
    store::{ActivityStore, StoreError},
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{query::query, row::Row};
use sqlx_sqlite::SqliteConnection;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Piece {
    pub session_id: i64,
    pub interruption: bool,
    pub start_ms: i64,
    pub end_ms: i64,
    pub attribution: Attribution,
    #[serde(skip)]
    pub app: String,
    #[serde(skip)]
    pub split: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub objective: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub duration_ms: i64,
    pub interruption_ms: i64,
    pub estimated: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Objectives {
    pub revision: i64,
    pub version: u32,
    pub pieces: Vec<Piece>,
    #[serde(skip)]
    pub(crate) previous: Option<Vec<Option<String>>>,
    pub blocks: Vec<Block>,
    pub app_switches: usize,
    pub objective_switches: usize,
    pub attributed_ms: i64,
    pub intent: Option<Intent>,
    pub can_undo: bool,
    pub stale: bool,
    pub unavailable: Vec<Source>,
    pub roots: Vec<Folder>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Folder {
    pub id: i64,
    pub name: String,
}

impl Objectives {
    pub(crate) fn group(&mut self) {
        self.app_switches = self
            .pieces
            .windows(2)
            .filter(|w| w[0].app != w[1].app)
            .count();
        // Bridge only a return to the same confirmed objective. Leave the
        // intervening pieces intact for inspection, outside the block total.
        let mut prior: Option<usize> = None;
        for index in 0..self.pieces.len() {
            let p = &self.pieces[index];
            if p.split {
                prior = None;
            }
            if p.attribution.confidence != Confidence::Verified {
                continue;
            }
            if let Some(i) = prior {
                let first = &self.pieces[i];
                if first.attribution.objective == p.attribution.objective
                    && p.start_ms - first.end_ms < 120_000
                {
                    for piece in &mut self.pieces[i + 1..index] {
                        piece.interruption = true;
                    }
                }
            }
            prior = Some(index);
        }
        let mut previous = None;
        let mut boundary = false;
        for p in &self.pieces {
            if p.interruption {
                continue;
            }
            boundary |= p.split;
            let Some(name) = p.attribution.objective.as_deref() else {
                continue;
            };
            let estimated = p.attribution.confidence == Confidence::Estimated;
            let duration = p.end_ms - p.start_ms;
            self.attributed_ms += duration;
            if let Some(prev) = previous {
                if prev != name {
                    self.objective_switches += 1;
                }
            }
            previous = Some(name);
            if let Some(last) = self.blocks.last_mut() {
                let gap = p.start_ms - last.end_ms;
                if last.objective == name && !boundary && (0..120_000).contains(&gap) {
                    last.duration_ms += duration;
                    last.interruption_ms += gap;
                    last.end_ms = p.end_ms;
                    last.estimated |= estimated;
                    continue;
                }
            }
            self.blocks.push(Block {
                objective: name.to_owned(),
                start_ms: p.start_ms,
                end_ms: p.end_ms,
                duration_ms: duration,
                interruption_ms: 0,
                estimated,
            });
            boundary = false;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Intent {
    pub id: i64,
    pub label: String,
    pub started_at: i64,
    pub deadline: Option<i64>,
    pub ended_at: Option<i64>,
    pub reason: Option<String>,
    pub reminder: bool,
    #[serde(skip)]
    pub absent_ms: Option<i64>,
    #[serde(skip)]
    pub sleep_ms: Option<i64>,
    #[serde(skip)]
    pub resume_ms: i64,
}
pub(crate) async fn intents(
    conn: &mut SqliteConnection,
    from: i64,
    to: i64,
) -> Result<Vec<Intent>, StoreError> {
    let rows=query("SELECT id,label,start_ms,deadline,end_ms,reason,absent_ms,sleep_ms,resume_ms FROM activity_intents
 WHERE (start_ms<? AND (end_ms IS NULL OR end_ms>?)) OR id=(SELECT max(id) FROM activity_intents) ORDER BY id")
 .bind(to).bind(from).fetch_all(conn).await?;
    Ok(rows
        .into_iter()
        .map(|r| Intent {
            id: r.get(0),
            label: r.get(1),
            started_at: r.get(2),
            deadline: r.get(3),
            ended_at: r.get(4),
            reason: r.get(5),
            reminder: false,
            absent_ms: r.get(6),
            sleep_ms: r.get(7),
            resume_ms: r.get(8),
        })
        .collect())
}

// A suspended interval can begin on a different day from the report. Only
// explicit sleep, lock and observed idle count. A missing tick is not sleep.
pub(crate) async fn settle(store: &ActivityStore, now: DateTime<Utc>) -> Result<bool, StoreError> {
    let now_ms = now.timestamp_millis();
    let Some(current) = intents(&mut *store.pool().acquire().await?, now_ms, now_ms)
        .await?
        .pop()
        .filter(|i| i.ended_at.is_none())
    else {
        return Ok(false);
    };
    let mut end = current
        .deadline
        .filter(|&d| d <= now_ms)
        .map(|d| (d, "scheduled"));
    let mut reminder = false;
    if current.absent_ms.is_some() || current.sleep_ms.is_some() {
        let mut periods = BTreeSet::new();
        let rows=query("SELECT start_ms,CASE WHEN id=(SELECT MAX(id) FROM capture_intervals) THEN ? ELSE end_ms END,reason FROM capture_intervals WHERE source='local' AND level IS NULL AND reason IN ('sleep','locked','idle') AND start_ms<? AND (end_ms>? OR id=(SELECT MAX(id) FROM capture_intervals))")
   .bind(now_ms).bind(now_ms).bind(current.resume_ms).fetch_all(store.pool()).await?;
        for r in rows {
            periods.insert((
                r.get::<i64, _>(0),
                r.get::<i64, _>(1),
                r.get::<&str, _>(2) == "sleep",
            ));
        }
        if let Some(from) = DateTime::from_timestamp_millis(current.resume_ms) {
            let mut gaps = super::db::gaps_between(store, from, now).await?;
            gaps.extend(super::ongoing_gap(store, now).await?);
            for g in gaps {
                use super::builder::GapKind;
                if matches!(g.kind, GapKind::Locked | GapKind::Sleep | GapKind::Idle) {
                    if let Some((a, b)) = super::stats::span(&g.started_at, &g.ended_at) {
                        periods.insert((a, b, g.kind == GapKind::Sleep));
                    }
                }
            }
        }
        for sleep in [true, false] {
            let Some(limit) = (if sleep {
                current.sleep_ms
            } else {
                current.absent_ms
            }) else {
                continue;
            };
            let runs = super::stats::union(
                periods
                    .iter()
                    .filter(|(_, _, s)| *s == sleep)
                    .map(|(a, b, _)| (*a, (*b).min(now_ms)))
                    .collect(),
            );
            for (a, b) in runs {
                if a < current.resume_ms && current.resume_ms > current.started_at {
                    continue;
                }
                let start = a.max(current.started_at);
                if b == now_ms && b - start >= 900_000 {
                    reminder = true;
                }
                if b - start >= limit && end.map_or(true, |(d, _)| start + limit <= d) {
                    end = Some((start, if sleep { "sleep" } else { "absence" }));
                }
            }
        }
    }
    let Some((at, reason)) = end else {
        return Ok(reminder);
    };
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    let count=query("UPDATE activity_intents SET end_ms=?,reason=? WHERE id=? AND end_ms IS NULL AND resume_ms=?")
 .bind(at).bind(reason).bind(current.id).bind(current.resume_ms).execute(&mut *tx).await?.rows_affected();
    if count > 0 {
        let revision = query(
            "INSERT INTO activity_revisions(action,from_ms,to_ms,target) VALUES('auto',?,?,?)",
        )
        .bind(at)
        .bind(now_ms)
        .bind(current.id)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        crate::activity::rules::mark_stale(&mut tx, revision, at, now_ms).await?;
    }
    tx.commit().await?;
    Ok(false)
}
