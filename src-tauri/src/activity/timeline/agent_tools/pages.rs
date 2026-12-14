//! Opaque, short-lived continuation handles. Keep only bounds, positions and
//! fingerprints in memory. Each request must reproduce the authorized rows.
use super::*;
use crate::mcp_server::{channel::MAX_LINE_BYTES, protocol};
use sha2::{Digest, Sha256};
use sqlx::{query::query, row::Row};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Hash = [u8; 32];
fn digest(value: &Value) -> Hash {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, value).expect("JSON value");
    hash.finalize().into()
}

pub(crate) fn restart() -> AppError {
    AppError::new(
        "activity_cursor_invalid",
        "Activity or access changed, or the cursor expired. Restart without a cursor.",
    )
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cut {
    pub sessions: i64,
    pub gaps: i64,
    pub blocks: i64,
    pub windows: i64,
    pub search: i64,
    pub streams: i64,
    pub capture: i64,
    pub stream_hours: i64,
    pub hour_reports: i64,
    pub summaries: i64,
    pub inputs: i64,
    pub parallel: i64,
    pub frames: i64,
}
impl Cut {
    pub const LIVE: Self = Self {
        sessions: i64::MAX,
        gaps: i64::MAX,
        blocks: i64::MAX,
        windows: i64::MAX,
        search: i64::MAX,
        streams: i64::MAX,
        capture: i64::MAX,
        stream_hours: i64::MAX,
        hour_reports: i64::MAX,
        summaries: i64::MAX,
        inputs: i64::MAX,
        parallel: i64::MAX,
        frames: i64::MAX,
    };
}

// An ordinal alone is unsafe on deletion or reordering. Pin the complete
// ordered projection and verify the last (time, id) of each collection.
#[derive(Default, Clone)]
struct Position {
    index: usize,
    instant: i64,
    identity: Hash,
}
fn key(row: &Value) -> (i64, Hash) {
    let instant = ["startedAt", "seenAt", "firstSeenAt", "hour"]
        .iter()
        .find_map(|key| {
            row[*key]
                .as_str()
                .and_then(crate::activity::store::parse_time)
        })
        .map(|at| at.timestamp_millis())
        .or_else(|| row["startMs"].as_i64())
        .unwrap_or_default();
    let id = ["id", "reference", "sessionId", "hour", "tag", "path"]
        .iter()
        .find_map(|key| row.get(*key))
        .unwrap_or(row);
    (instant, digest(id))
}

#[derive(Clone)]
pub(crate) struct Page {
    pub now: DateTime<Utc>,
    pub cut: Cut,
    pub dictation_cut: Option<i64>,
    scope: Hash,
    fingerprint: Option<Hash>,
    positions: BTreeMap<String, Position>,
}
static PAGES: Mutex<VecDeque<(Uuid, Instant, Page)>> = Mutex::new(VecDeque::new());

impl Page {
    pub async fn start(
        store: &ActivityStore,
        settings: &ActivitySettings,
        name: &str,
        args: &Value,
        now: DateTime<Utc>,
        authority: Value,
    ) -> Result<Self, AppError> {
        let row = query(
            "SELECT salt,(SELECT coalesce(max(id),0) FROM activity_revisions),
            (SELECT coalesce(max(id),0) FROM timeline_sessions),
            (SELECT coalesce(max(id),0) FROM timeline_gaps),
            (SELECT coalesce(max(id),0) FROM coding_agent_blocks),
            (SELECT coalesce(max(rowid),0) FROM timeline_session_windows),
            (SELECT coalesce(max(rowid),0) FROM timeline_search),
            (SELECT coalesce(max(id),0) FROM day_workstreams),
            (SELECT coalesce(max(id),0) FROM capture_intervals),
            (SELECT coalesce(max(rowid),0) FROM day_workstream_hours),
            (SELECT coalesce(max(rowid),0) FROM day_hour_reports),
            (SELECT coalesce(max(rowid),0) FROM day_summaries),
            (SELECT coalesce(max(id),0) FROM input_events),
            (SELECT coalesce(max(id),0) FROM parallel_intervals),
            (SELECT coalesce(max(last_frame_id),0) FROM processing_cursor WHERE consumer='timeline'), (SELECT revision FROM trace_generation WHERE id=1)
            FROM activity_identity WHERE id=1",
        )
        .fetch_one(store.pool())
        .await
        .map_err(|_| {
            AppError::new(
                "activity_read_failed",
                "Activity is unavailable. Restart the query.",
            )
        })?;
        let mut filters = args.clone();
        let cursor = filters.as_object_mut().and_then(|o| o.remove("cursor"));
        let scope = digest(&json!([
            row.get::<String, _>(0),
            row.get::<i64, _>(1),
            row.get::<i64, _>(15),
            name,
            filters,
            settings,
            authority,
            protocol::read_envelope().0,
            protocol::local_time_zone_name()
        ]));
        if let Some(cursor) = cursor {
            let token = cursor
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok().filter(|u| u.to_string() == s))
                .ok_or_else(restart)?;
            let pages = PAGES.lock().map_err(|_| restart())?;
            return pages
                .iter()
                .find(|(id, at, p)| {
                    *id == token
                        && at.elapsed() < Duration::from_secs(900)
                        && p.scope == scope
                        && now >= p.now
                })
                .map(|(_, _, page)| page.clone())
                .ok_or_else(restart);
        }
        Ok(Self {
            now,
            scope,
            cut: Cut {
                sessions: row.get(2),
                gaps: row.get(3),
                blocks: row.get(4),
                windows: row.get(5),
                search: row.get(6),
                streams: row.get(7),
                capture: row.get(8),
                stream_hours: row.get(9),
                hour_reports: row.get(10),
                summaries: row.get(11),
                inputs: row.get(12),
                parallel: row.get(13),
                frames: row.get(14),
            },
            dictation_cut: None,
            fingerprint: None,
            positions: BTreeMap::new(),
        })
    }

    // Freeze the upper bound, never the permission to retain old data.
    pub fn settings(&self, settings: &ActivitySettings, now: DateTime<Utc>) -> ActivitySettings {
        let mut effective = settings.clone();
        if now > self.now {
            for layer in crate::activity::settings::Layer::ALL {
                let floor = settings.floor(layer, now);
                effective.retention_floors.insert(layer, floor);
            }
        }
        effective
    }

    pub fn first(&self) -> bool {
        self.fingerprint.is_none()
    }

    /// Paths in continuations refer to the complete logical object, before
    /// slicing any array. The first page keeps legacy previews unchanged.
    pub fn finish(
        mut self,
        mut result: Value,
        collections: &[(&str, usize)],
    ) -> Result<Value, AppError> {
        let first = self.first();
        let mut chunks = Vec::new();
        let mut groups = Vec::new();
        for &(path, cap) in collections {
            if let Some(Value::Array(rows)) = result.pointer_mut(path) {
                let mut rows = std::mem::take(rows);
                for (i, item) in rows.iter_mut().enumerate() {
                    preview(item, &format!("{path}/{i}"), &mut chunks);
                }
                groups.push((path, cap.min(300), rows));
            }
        }
        preview(&mut result, "", &mut chunks);
        if !chunks.is_empty() || result.get("summary").is_some() {
            result["continuations"] = json!([]);
            groups.push(("/continuations", 300, chunks));
        }
        let mut hash = Sha256::new();
        for (path, _, rows) in &groups {
            serde_json::to_writer(&mut hash, &(path, rows)).expect("JSON records");
        }
        for field in [
            "summary",
            "state",
            "session",
            "textExcerpt",
            "revision",
            "comparison",
            "coverage",
            "totals",
            "stats",
        ] {
            serde_json::to_writer(&mut hash, &result[field]).expect("JSON metadata");
        }
        let takes = &result["sources"]["dictations"];
        serde_json::to_writer(
            &mut hash,
            &(&takes["count"], &takes["recordedDays"], &takes["state"]),
        )
        .expect("dictation counts");
        let signature: Hash = hash.finalize().into();
        if self
            .fingerprint
            .replace(signature)
            .is_some_and(|old| old != signature)
        {
            return Err(restart());
        }
        if !first {
            for key in [
                "summary",
                "stats",
                "totals",
                "textExcerpt",
                "comparison",
                "focusedMinutes",
                "idleMinutes",
                "awayMinutes",
                "categories",
                "topApps",
                "focusMs",
                "longestMs",
                "appSwitches",
                "objectiveSwitches",
                "interruptions",
                "returns",
                "interruptionMs",
                "reopened",
                "repetitions",
            ] {
                result.as_object_mut().unwrap().remove(key);
            }
            if let Some(panel) = result.get_mut("panels").and_then(Value::as_object_mut) {
                panel.retain(|k, _| k == "workstreams");
            }
        }
        let token = Uuid::new_v4();
        result["nextCursor"] = json!(token.to_string());
        result["truncated"] = json!(true);
        result["hasMore"] = json!(true);
        result["complete"] = json!(false);
        // JSON text is itself encoded inside a JSON-RPC string. Count both
        // escape passes, the original request id and the terminating newline.
        let budget = MAX_LINE_BYTES.saturating_sub(protocol::read_envelope().1 + 1);
        let mut left = budget.saturating_sub(wire_len(&result));
        let mut more = false;
        let mut progress = false;
        for (path, cap, rows) in groups {
            let pos = self.positions.entry(path.to_owned()).or_default();
            if pos.index > 0
                && rows.get(pos.index - 1).map(key) != Some((pos.instant, pos.identity))
            {
                return Err(restart());
            }
            if path == "/continuations" && (first || more) {
                more |= !rows.is_empty();
                continue;
            }
            let count = rows.len();
            let output = result
                .pointer_mut(path)
                .and_then(Value::as_array_mut)
                .ok_or_else(restart)?;
            let mut per_array = BTreeMap::new();
            let mut previous = None;
            for row in rows.into_iter().skip(pos.index).take(cap) {
                if path == "/continuations" {
                    let current = digest(&row["path"]);
                    if row.get("text").is_some() {
                        if previous.replace(current) == Some(current) {
                            break;
                        }
                    } else {
                        let n = per_array.entry(current).or_insert(0);
                        let field = row["path"]
                            .as_str()
                            .and_then(|s| s.rsplit('/').next())
                            .unwrap_or("");
                        if *n >= nested_cap(field) {
                            break;
                        }
                        *n += 1;
                    }
                }
                let cost = wire_len(&row) + usize::from(!output.is_empty());
                if cost > left {
                    break;
                }
                left -= cost;
                (pos.instant, pos.identity) = key(&row);
                pos.index += 1;
                output.push(row);
                progress = true;
            }
            more |= pos.index < count;
        }
        if !more {
            result["hasMore"] = json!(false);
            result["complete"] = json!(true);
            result["nextCursor"] = Value::Null;
            result["truncated"] = json!(false);
        }
        if wire_len(&result) > budget || (more && !progress && !first) {
            return Err(AppError::new(
                "activity_request_too_large",
                "Restart with a shorter request id.",
            ));
        }
        if more {
            let mut pages = PAGES.lock().map_err(|_| restart())?;
            while pages.len() >= 512
                || pages
                    .front()
                    .is_some_and(|(_, t, _)| t.elapsed() >= Duration::from_secs(900))
            {
                pages.pop_front();
            }
            pages.push_back((token, Instant::now(), self));
        }
        Ok(result)
    }
}

fn wire_len(value: &Value) -> usize {
    let raw = value.to_string();
    raw.len() + raw.bytes().filter(|b| matches!(b, b'"' | b'\\')).count()
}

fn nested_cap(field: &str) -> usize {
    match field {
        "hours" => 24,
        "activities" => 20,
        _ => 300,
    }
}

// Preserve character ceilings without ever splitting a Unicode scalar. A
// continuation appends text or one nested record at its original array index.
fn preview(value: &mut Value, path: &str, chunks: &mut Vec<Value>) {
    let field = path.rsplit('/').next().unwrap_or_default();
    match value {
        Value::String(s) => {
            let cap = match field {
                "headline" | "title" | "note" | "description"
                    if path.starts_with("/summary/")
                        || path.starts_with("/workstreams/")
                        || path.starts_with("/hourReports/")
                        || path.starts_with("/panels/") =>
                {
                    500
                }
                "narrative" => 20_000,
                "summary"
                    if path.starts_with("/workstreams/") || path.starts_with("/hourReports/") =>
                {
                    4_000
                }
                "textExcerpt" => 1500,
                _ => 32_768,
            };
            if let Some((split, _)) = s.char_indices().nth(cap) {
                let tail = s.split_off(split);
                let mut rest = tail.as_str();
                let mut offset = cap;
                while !rest.is_empty() {
                    let n = rest.char_indices().nth(cap).map_or(rest.len(), |(i, _)| i);
                    chunks.push(json!({"path":path,"offset":offset,"text":&rest[..n]}));
                    offset += cap;
                    rest = &rest[n..];
                }
            }
        }
        Value::Object(o) => {
            let before = chunks.len();
            for (key, v) in o.iter_mut() {
                preview(v, &format!("{path}/{key}"), chunks);
            }
            if chunks.len() != before && o.contains_key("truncated") {
                o.insert("truncated".into(), json!(true));
            }
        }
        Value::Array(rows) => {
            // Several independent arrays can share the legacy object (e.g.
            // standup columns). Bound its preview even with very long items.
            let cap = nested_cap(field);
            let mut keep = 0;
            let mut remaining = 512 * 1024;
            for (index, row) in rows.iter_mut().enumerate() {
                let mut parts = vec![];
                preview(row, &format!("{path}/{index}"), &mut parts);
                let cost = wire_len(row) + 1;
                if index == keep && index < cap && cost <= remaining {
                    keep += 1;
                    remaining -= cost;
                } else {
                    chunks.push(json!({"path":path,"index":index,"value":row.take()}));
                }
                chunks.extend(parts);
            }
            rows.truncate(keep);
        }
        _ => {}
    }
}
