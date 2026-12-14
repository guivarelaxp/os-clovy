//! The only derivative of a batch is coverage, projected on read. It never
//! becomes a frame, activity session, search document, or project fact.
use super::{invalid, trace::Parsed, Selection, Span};
use crate::activity::{
    attribution::opaque,
    filter,
    settings::ActivitySettings,
    store::{parse_time, timestamp, ActivityStore, StoreError},
    timeline::{
        session_excluded,
        stats::{intersect, subtract, union},
    },
};
use chrono::{DateTime, Local, Utc};
use serde_json::{json, Value};
use sqlx::{query::query, row::Row};
use sqlx_sqlite::SqliteConnection;
use std::collections::{BTreeMap, BTreeSet};

fn time(ms: i64) -> Result<DateTime<Utc>, StoreError> {
    DateTime::from_timestamp_millis(ms).ok_or_else(invalid)
}
fn millis(s: &str) -> Result<i64, StoreError> {
    parse_time(s)
        .map(|t| t.timestamp_millis())
        .ok_or_else(invalid)
}
fn total(runs: &[Span]) -> i64 {
    runs.iter().map(|(a, b)| b - a).sum()
}
fn seconds(ms: i64) -> Value {
    if ms % 1000 == 0 {
        json!(ms / 1000)
    } else {
        json!(ms as f64 / 1000.)
    }
}

#[derive(Default)]
struct Clock {
    protected: Vec<Span>,
    occupied: Vec<Span>,
    local: BTreeMap<String, Vec<Span>>,
}
impl Clock {
    // Native capture and all exclusion decisions are read in the same SQLite
    // snapshot as existing batches. BEGIN IMMEDIATE serializes confirmations.
    async fn load(
        conn: &mut SqliteConnection,
        settings: &ActivitySettings,
        (lo, hi): Span,
    ) -> Result<Self, StoreError> {
        let mut c = Self::default();
        if lo >= hi {
            return Ok(c);
        }
        let from = timestamp(time(lo)?);
        let to = timestamp(time(hi)?);
        let rows = query(
            "SELECT start_ms,end_ms FROM activity_removals WHERE end_ms>?1 AND start_ms<?2 UNION
         ALL SELECT start_ms,end_ms FROM retained_spans WHERE end_ms>?1 AND start_ms<?2 UNION
         ALL SELECT from_ms,to_ms FROM activity_revisions r WHERE action='edit' AND edit IS
         NOT NULL AND to_ms>?1 AND from_ms<?2 AND
         coalesce(json_extract(edit,'$.edit.kind'),'correction')!='rule' AND NOT EXISTS(SELECT
         1 FROM activity_revisions u WHERE u.action='undo' AND u.target=r.id)",
        )
        .bind(lo)
        .bind(hi)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            c.protected.push((row.get(0), row.get(1)));
        }
        let rows = query(
            "SELECT start_ms,end_ms,level,reason,id=(SELECT max(id) FROM capture_intervals) FROM
         capture_intervals WHERE source='local' AND start_ms<?2 AND (end_ms>?1 OR id=(SELECT
         max(id) FROM capture_intervals))",
        )
        .bind(lo)
        .bind(hi)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            let span = (row.get(0), row.get(1));
            if row.get::<Option<&str>, _>(2).is_some() {
                c.occupied.push(span);
            } else if !matches!(
                row.get::<&str, _>(3),
                "permissions" | "storage" | "key" | "stalled" | "unavailable" | "unknown"
            ) {
                c.protected.push((
                    span.0,
                    if row.get::<bool, _>(4) && row.get::<&str, _>(3) != "clock" {
                        hi
                    } else {
                        span.1
                    },
                ));
            }
        }
        let rows = query(
            "SELECT started_at,coalesce(ended_at,?2) FROM pauses WHERE started_at<?2 AND (ended_at
         IS NULL OR ended_at>?1) UNION ALL SELECT started_at,ended_at FROM timeline_gaps WHERE
         started_at<?2 AND ended_at>?1 AND coalesce((SELECT kind FROM timeline_gap_evidence
         WHERE gap_id=timeline_gaps.id),kind) NOT IN ('unknown','permissions','error')",
        )
        .bind(&from)
        .bind(&to)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            c.protected.push((millis(row.get(0))?, millis(row.get(1))?));
        }
        if settings.work_hours.enabled {
            // The saved schedule belongs to the installation, independently of
            // which time zone the user chose for the comparison bounds.
            let mut a = lo;
            while a < hi {
                let b = hi.min((a.div_euclid(60000) + 1) * 60000);
                if !filter::within_work_hours(
                    &settings.work_hours,
                    time(a)?.with_timezone(&Local).naive_local(),
                ) {
                    c.protected.push((a, b));
                }
                a = b;
            }
        }
        let mut denied = BTreeSet::new();
        if !settings.ignored_domains.is_empty() {
            let rows = query(
                "SELECT w.session_id,w.browser_url FROM timeline_session_windows w JOIN
         timeline_sessions s ON s.id=w.session_id WHERE s.started_at<? AND s.ended_at>? AND
         w.browser_url<>''",
            )
            .bind(&to)
            .bind(&from)
            .fetch_all(&mut *conn)
            .await?;
            for row in rows {
                if filter::url_matches_domains(row.get(1), &settings.ignored_domains) {
                    denied.insert(row.get::<i64, _>(0));
                }
            }
        }
        let mut previous = lo;
        let rows = query(
            "SELECT id,started_at,ended_at,app_name,bundle_id,context_kind,context FROM
         timeline_sessions WHERE started_at<? AND ended_at>? ORDER BY started_at,id",
        )
        .bind(&to)
        .bind(&from)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            let a = millis(row.get(1))?;
            let b = millis(row.get(2))?;
            let name: &str = row.get(3);
            let bundle: Option<&str> = row.get(4);
            let domain = if row.get::<Option<&str>, _>(5) == Some("domain") {
                row.get(6)
            } else {
                None
            };
            if denied.contains(&row.get(0))
                || session_excluded(name, bundle, domain, None, settings)
            {
                c.protected.push((a, b));
            } else if b > previous {
                c.local
                    .entry(bundle.unwrap_or(name).trim().to_lowercase())
                    .or_default()
                    .push((a.max(previous), b.min(hi)));
            }
            c.occupied.push((a, b));
            previous = previous.max(b);
        }
        // Include frames pending ETL, even if no session has been closed yet.
        let rows = query(
            "SELECT captured_at FROM frames WHERE captured_at>=? AND captured_at<? AND
         id>coalesce((SELECT last_frame_id FROM processing_cursor WHERE
         consumer='timeline'),0)",
        )
        .bind(timestamp(time(lo - 2000)?))
        .bind(&to)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            let a = millis(row.get(0))?;
            c.occupied.push((a, a + 2000));
        }
        c.protected = union(c.protected);
        c.occupied = union(c.occupied);
        Ok(c)
    }
}

async fn salt(conn: &mut SqliteConnection) -> Result<String, StoreError> {
    Ok(query("SELECT salt FROM activity_identity WHERE id=1")
        .fetch_one(conn)
        .await?
        .get(0))
}
fn key(salt: &str, s: &str) -> String {
    opaque(salt, &s.trim().to_lowercase())
}
pub(crate) async fn visible(
    store: &ActivityStore,
    settings: &ActivitySettings,
    (lo, hi): Span,
) -> Result<Vec<Span>, StoreError> {
    if lo >= hi || !settings.enabled {
        return Ok(vec![]);
    }
    let mut tx = store.pool().begin().await?;
    let rows =
        query("SELECT start_ms,end_ms,identity,app FROM trace_spans WHERE end_ms>? AND start_ms<?")
            .bind(lo)
            .bind(hi)
            .fetch_all(&mut *tx)
            .await?;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let salt = salt(&mut tx).await?;
    let denied: BTreeSet<_> = settings
        .ignored_apps
        .iter()
        .map(|s| key(&salt, s))
        .collect();
    let mut imports = vec![];
    for row in rows {
        if !denied.contains(row.get::<&str, _>(2)) && !denied.contains(row.get::<&str, _>(3)) {
            imports.push((lo.max(row.get(0)), hi.min(row.get(1))));
        }
    }
    let c = Clock::load(&mut tx, settings, (lo, hi)).await?;
    Ok(subtract(
        &subtract(&union(imports), &c.protected),
        &c.occupied,
    ))
}

pub struct Plan {
    salt: String,
    apps: Vec<Value>,
    overlap: i64,
    duplicates: usize,
    errors: usize,
    pub denied: usize,
    pub previous: bool,
    spans: Vec<(i64, i64, String, String)>,
}
impl Plan {
    pub fn seconds(&self) -> Value {
        seconds(self.spans.iter().map(|(a, b, _, _)| b - a).sum())
    }
    pub fn preview(&self, token: String) -> Value {
        json!({
            "apps": self.apps,
            "recoverableSeconds": self.seconds(),
            "overlapSeconds": seconds(self.overlap),
            "duplicates": self.duplicates,
            "errors": self.errors,
            "denied": self.denied,
            "token": token
        })
    }
    pub fn token(&self, s: &Selection, profile: &str, settings: &ActivitySettings) -> String {
        opaque(
            &self.salt,
            &json!([
                profile,
                settings,
                s.device,
                s.time_zone,
                s.from,
                s.to,
                opaque("csv", &s.csv),
                self.spans,
                self.preview(String::new())
            ])
            .to_string(),
        )
    }
    pub async fn save(
        &self,
        conn: &mut SqliteConnection,
        s: &Selection,
    ) -> Result<Value, StoreError> {
        if self.spans.is_empty() {
            return Ok(json!({"addedSeconds":0}));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (a, b) = s.range()?;
        query("INSERT INTO trace_batches VALUES(?,'trace-0.2.1',?,?,?)")
            .bind(&id)
            .bind(key(&self.salt, &s.device))
            .bind(a)
            .bind(b)
            .execute(&mut *conn)
            .await?;
        for (start, end, bundle, app) in &self.spans {
            query("INSERT INTO trace_spans VALUES(?,?,?,?,?)")
                .bind(&id)
                .bind(start)
                .bind(end)
                .bind(bundle)
                .bind(app)
                .execute(&mut *conn)
                .await?;
        }
        Ok(json!({"id":id,"addedSeconds":self.seconds()}))
    }
}

// Sweep both raw rows and per-app unions. Overlaps within one app count
// once. No app gets to win an unresolved conflict on an unknown interval.
fn overlapping(spans: impl Iterator<Item = Span>) -> Vec<Span> {
    let mut edges = BTreeMap::<i64, i32>::new();
    for (a, b) in spans {
        *edges.entry(a).or_default() += 1;
        *edges.entry(b).or_default() -= 1;
    }
    let (mut count, mut start) = (0, 0);
    let mut out = vec![];
    for (end, delta) in edges {
        if count > 1 {
            out.push((start, end))
        }
        count += delta;
        start = end;
    }
    union(out)
}
pub async fn compare(
    conn: &mut SqliteConnection,
    settings: &ActivitySettings,
    range: Span,
    parsed: Parsed,
) -> Result<Plan, StoreError> {
    let salt = salt(conn).await?;
    let c = Clock::load(conn, settings, range).await?;
    let mut plan = Plan {
        salt,
        apps: vec![],
        overlap: 0,
        duplicates: parsed.duplicates,
        errors: parsed.errors,
        denied: parsed.denied,
        previous: false,
        spans: vec![],
    };
    if range.0 >= range.1 {
        return Ok(plan);
    }
    let mut prior = vec![];
    let rows = query("SELECT start_ms,end_ms FROM trace_spans WHERE end_ms>? AND start_ms<?")
        .bind(range.0)
        .bind(range.1)
        .fetch_all(conn)
        .await?;
    for r in rows {
        prior.push((r.get(0), r.get(1)));
    }
    let prior = union(prior);
    let allowed = subtract(&[range], &c.protected);
    let mut groups = BTreeMap::<String, (String, Vec<Span>)>::new();
    for r in parsed.rows {
        groups
            .entry(r.bundle)
            .or_insert_with(|| (r.app, vec![]))
            .1
            .push(r.span);
    }
    let all = || groups.values().flat_map(|(_, spans)| spans.iter().copied());
    plan.overlap = total(&intersect(&overlapping(all()), &allowed));
    for (_, spans) in groups.values_mut() {
        *spans = union(std::mem::take(spans));
    }
    let conflicts = overlapping(groups.values().flat_map(|(_, spans)| spans.iter().copied()));
    let local = union(c.local.values().flatten().copied().collect());
    let blocked = union([conflicts, c.occupied, parsed.withheld, prior.clone()].concat());
    for (bundle, (app, spans)) in groups {
        let runs = intersect(&spans, &allowed);
        if runs.is_empty() {
            continue;
        }
        let same = c.local.get(&bundle).map_or(&[][..], Vec::as_slice);
        let agree = total(&intersect(&runs, same));
        let common = total(&intersect(&runs, &local));
        plan.apps.push(json!({
             "id": key(&plan.salt, &bundle),
             "app": app,
             "agreeSeconds": seconds(agree),
             "differSeconds": seconds(common - agree)
        }));
        plan.previous |= !intersect(&runs, &prior).is_empty();
        for (a, b) in subtract(&runs, &blocked) {
            plan.spans
                .push((a, b, key(&plan.salt, &bundle), key(&plan.salt, &app)));
        }
    }
    Ok(plan)
}
pub async fn list(
    conn: &mut SqliteConnection,
    settings: &ActivitySettings,
    floor: i64,
) -> Result<Value, StoreError> {
    let salt = salt(conn).await?;
    let denied: BTreeSet<_> = settings
        .ignored_apps
        .iter()
        .map(|s| key(&salt, s))
        .collect();
    let mut groups = BTreeMap::<String, Vec<Span>>::new();
    let rows = query(
        "SELECT batch,start_ms,end_ms,identity,app FROM trace_spans WHERE end_ms>? ORDER BY
         start_ms",
    )
    .bind(floor)
    .fetch_all(conn)
    .await?;
    for row in rows {
        if !denied.contains(row.get::<&str, _>(3)) && !denied.contains(row.get::<&str, _>(4)) {
            groups
                .entry(row.get(0))
                .or_default()
                .push((floor.max(row.get(1)), row.get(2)));
        }
    }
    let mut batches: Vec<_> = groups
        .into_iter()
        .map(|(id, spans)| {
            json!({
                "id": id, "fromMs": spans[0].0,
                "toMs": spans[spans.len()-1].1,
                "seconds": seconds(total(&spans))
            })
        })
        .collect();
    batches.sort_by_key(|b| std::cmp::Reverse(b["fromMs"].as_i64()));
    Ok(Value::Array(batches))
}
pub async fn undo(conn: &mut SqliteConnection, id: &str) -> Result<Value, StoreError> {
    if query("DELETE FROM trace_batches WHERE id=?")
        .bind(id)
        .execute(conn)
        .await?
        .rows_affected()
        != 1
    {
        return Err(invalid());
    }
    Ok(json!({"removed":true}))
}
pub(crate) async fn erase(conn: &mut SqliteConnection, a: i64, b: i64) -> Result<(), StoreError> {
    let rows = query(
        "DELETE FROM trace_spans WHERE start_ms<? AND end_ms>? RETURNING
         batch,start_ms,end_ms,identity,app",
    )
    .bind(b)
    .bind(a)
    .fetch_all(&mut *conn)
    .await?;
    for r in rows {
        for (x, y) in [(r.get(1), a), (b, r.get(2))] {
            if x < y {
                query("INSERT INTO trace_spans VALUES(?,?,?,?,?)")
                    .bind(r.get::<&str, _>(0))
                    .bind(x)
                    .bind(y)
                    .bind(r.get::<&str, _>(3))
                    .bind(r.get::<&str, _>(4))
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    query(
        "DELETE FROM trace_batches WHERE NOT EXISTS(SELECT 1 FROM trace_spans WHERE
         batch=trace_batches.id)",
    )
    .execute(conn)
    .await?;
    Ok(())
}
