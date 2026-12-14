//! The read group: read-only views of the current data partition's notes,
//! dictations, and memories, and (only while capture is on) of the
//! installation's activity timeline and coding-agent blocks (activity has no
//! partition, ADR-0059). Offered to every connection, bound to a turn or
//! not. Names are fixed in the `clovy-mcp-server` spec of the OpenSpec change
//! `add-activity-intelligence`; `docs/mcp-server.md` lists them with their
//! arguments and limits.

mod reports;
use crate::activity::timeline::agent_tools::pages::{self, Page};
use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::{query::query, row::Row};
use sqlx_sqlite::SqlitePool;

use crate::activity::settings::ActivitySettings;
use crate::activity::store::ActivityStore;
use crate::activity::timeline::agent_tools::{
    self, gap_json, local, local_at, minutes, range, session_json, stats_json,
};
use crate::activity::timeline::stats::TimelineStatsDto;
use crate::activity::timeline::{detail_at, retention_floor, stats};
use crate::coding_agents::settings::CodingAgentSources;
use crate::day_intelligence::pipeline::{self, ReadContext};
use crate::day_intelligence::schedule::{LocalZone, SystemZone};
use crate::day_intelligence::sources::{
    coding_blocks_between, meetings_between, CodingBlock, DaySources, MeetingNote,
};
use crate::db::repositories::{dictation_window, Repositories};
use crate::domain::types::AppError;
use futures_util::future::BoxFuture;

use super::{ActivityAccess, McpData, ToolCtx, ToolGroup};

pub const SEARCH_NOTES: &str = "search_notes";
pub const GET_NOTE: &str = "get_note";
pub const LIST_NOTE_TRANSCRIPTS: &str = "list_note_transcripts";
pub const LIST_DICTATIONS: &str = "list_dictations";
pub const LIST_MEMORIES: &str = "list_memories";
pub const GET_ACTIVITY_STATS: &str = "get_activity_stats";
pub const GET_ACTIVE_SESSION: &str = "get_active_session";
pub const LIST_APP_USAGE: &str = "list_app_usage";
pub const GET_SESSION_DETAIL: &str = "get_session_detail";
pub const LIST_CODING_AGENT_SESSIONS: &str = "list_coding_agent_sessions";
pub const GET_DAY_SUMMARY: &str = "get_day_summary";
pub const GET_DAY_PANELS: &str = "get_day_panels";
const GET_CAPTURE_HEALTH: &str = "get_capture_health";
const GET_ACTIVITY_REPORT: &str = "get_activity_report";
const GET_PROJECT_HISTORY: &str = "get_project_history";
const GET_ACTIVITY_EVIDENCE: &str = "get_activity_evidence";
const GET_FOCUS_PATTERNS: &str = "get_focus_patterns";
const GET_CONTEXT_SWITCHES: &str = "get_context_switches";
const GET_AGENT_PRODUCTIVITY: &str = "get_agent_productivity";
const GET_REWORK_ANALYSIS: &str = "get_rework_analysis";
const GET_BEHAVIOR_TRENDS: &str = "get_behavior_trends";
pub const GET_DAY_SCHEDULE: &str = "get_day_schedule";

/// Activity tools, in catalog order.
pub const ACTIVITY_TOOLS: [&str; 19] = [
    agent_tools::GET_ACTIVITY_TIMELINE,
    agent_tools::SEARCH_ACTIVITY,
    GET_ACTIVITY_STATS,
    GET_ACTIVE_SESSION,
    LIST_APP_USAGE,
    GET_SESSION_DETAIL,
    LIST_CODING_AGENT_SESSIONS,
    GET_DAY_SUMMARY,
    GET_DAY_PANELS,
    GET_DAY_SCHEDULE,
    GET_CAPTURE_HEALTH,
    GET_ACTIVITY_REPORT,
    GET_PROJECT_HISTORY,
    GET_ACTIVITY_EVIDENCE,
    GET_FOCUS_PATTERNS,
    GET_CONTEXT_SWITCHES,
    GET_AGENT_PRODUCTIVITY,
    GET_REWORK_ANALYSIS,
    GET_BEHAVIOR_TRENDS,
];
const DATA_TOOLS: [&str; 5] = [
    SEARCH_NOTES,
    GET_NOTE,
    LIST_NOTE_TRANSCRIPTS,
    LIST_DICTATIONS,
    LIST_MEMORIES,
];

const SNIPPET_RADIUS_CHARS: usize = 160;
const NOTE_CONTENT_MAX_CHARS: usize = 20_000;
const TRANSCRIPT_PAGE_CHARS: usize = 40_000;
const DICTATION_MAX_CHARS: usize = 4_000;
const MEMORY_MAX_CHARS: usize = 4_000;
const DEFAULT_APP_USAGE: u64 = 20;
const MAX_APP_USAGE: u64 = 100;
const DEFAULT_CODING_AGENT_BLOCKS: u64 = 20;
const MAX_CODING_AGENT_BLOCKS: u64 = 50;
const MAX_DAY_WORKSTREAMS: usize = 20;
const MAX_DAY_HOUR_REPORTS: usize = 24;
/// How far back `get_active_session` looks for the session going on now.
const ACTIVE_LOOKBACK_HOURS: i64 = 12;

pub fn is_activity_tool(name: &str) -> bool {
    ACTIVITY_TOOLS.contains(&name)
}

pub(crate) fn is_read_tool(name: &str) -> bool {
    DATA_TOOLS.contains(&name) || is_activity_tool(name)
}

/// The tools of this file as a [`ToolGroup`].
pub struct ReadTools;

impl ToolGroup for ReadTools {
    fn needs_turn(&self) -> bool {
        false
    }

    fn owns(&self, name: &str) -> bool {
        is_read_tool(name)
    }

    fn descriptors(&self, ctx: &ToolCtx<'_>) -> Vec<Value> {
        descriptors(&ctx.data.activity)
    }

    fn catalog<'a>(&'a self, ctx: &'a ToolCtx<'a>) -> BoxFuture<'a, Vec<Value>> {
        Box::pin(async move {
            let mut catalog = Vec::new();
            for descriptor in self.descriptors(ctx) {
                let Some(name) = descriptor["name"].as_str() else {
                    continue;
                };
                match routine_read_allowed(ctx, name).await {
                    Ok(true) => catalog.push(descriptor),
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(code = %error.code, "Read tool permissions unavailable");
                    }
                }
            }
            catalog
        })
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolCtx<'a>,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, AppError>> {
        Box::pin(async move {
            // Catalogs are hints, not grants: recheck before arguments or
            // data access in case the owner revoked the routine's toolset.
            if !routine_read_allowed(ctx, name).await? {
                return Err(AppError::new(
                    "routine_tool_not_enabled",
                    "This tool is not enabled for the routine.",
                ));
            }
            let current = || {
                use tauri::Manager;
                match (ctx.app, &ctx.data.activity) {
                    (
                        Some(app),
                        ActivityAccess::Open { settings, .. }
                        | ActivityAccess::Linked { settings, .. },
                    ) if is_activity_tool(name) => app
                        .try_state::<crate::activity::ActivityState>()
                        .and_then(|s| s.shared())
                        .is_some_and(|shared| shared.settings() == *settings),
                    _ => true,
                }
            };
            let changed = || AppError::new("activity_changed", "Read the period again.");
            if !current() {
                return Err(changed());
            }
            let result = Box::pin(call(ctx, name, arguments)).await?;
            if !current() {
                return Err(changed());
            }
            Ok(result)
        })
    }
}

async fn routine_read_allowed(ctx: &ToolCtx<'_>, name: &str) -> Result<bool, AppError> {
    let Some(binding) = ctx.binding else {
        return Ok(true);
    };
    super::routine_tool_allowed(&ctx.data.notes, binding, name).await
}

fn read_only(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": { "readOnlyHint": true, "openWorldHint": false, "idempotentHint": true },
    })
}

fn range_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "from": { "type": "string", "description": "Start, RFC 3339 with offset (default: local midnight today)." },
            "to": { "type": "string", "description": "End, RFC 3339 with offset (default: now)." }
        },
        "additionalProperties": false
    })
}

/// The `tools/list` catalog: data tools always, activity tools only while
/// capture is on.
fn descriptors(activity: &ActivityAccess) -> Vec<Value> {
    let mut tools = vec![
        read_only(
            SEARCH_NOTES,
            "Search the user's Clovy meeting notes (titles, note text, and transcripts) for a word or phrase. Returns each matching note's id, title, a snippet around the match, and dates, newest first. Use get_note with the id for the full note.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Word or phrase to find (case-insensitive)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20, "default": 10 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        read_only(
            GET_NOTE,
            "Read one Clovy note by id, including its authoritative transcripts. Long text comes in character pages.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "contentOffset": { "type": "integer", "minimum": 0, "default": 0, "description": "Character offset into the note content." },
                    "transcriptOffset": { "type": "integer", "minimum": 0, "default": 0, "description": "Character offset into the transcript." }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        read_only(LIST_NOTE_TRANSCRIPTS, "List authoritative transcript records for a note, in recording order. Page long record text with textOffset.", json!({"type":"object","properties":{"id":{"type":"string"},"offset":{"type":"integer","minimum":0},"textOffset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":50}},"required":["id"],"additionalProperties":false})),
        read_only(
            LIST_DICTATIONS,
            "List the user's recent Clovy dictations (limited by profile retention), newest first, optionally only those containing `query`.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "additionalProperties": false
            }),
        ),
        read_only(
            LIST_MEMORIES,
            "List what Clovy remembers about the user (global memories and, with `projectId`, that project's), newest first.",
            json!({
                "type": "object",
                "properties": {
                    "projectId": { "type": "string" },
                    "includeGlobal": { "type": "boolean", "default": true },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20, "default": 8 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "additionalProperties": false
            }),
        ),
    ];
    if !activity.offered() {
        return tools;
    }
    for descriptor in agent_tools::descriptors(true) {
        tools.push(read_only(
            descriptor["name"].as_str().unwrap_or_default(),
            descriptor["description"].as_str().unwrap_or_default(),
            descriptor["parameters"].clone(),
        ));
    }
    tools.extend([
        read_only(
            GET_ACTIVITY_STATS,
            "Totals for a period of the user's activity: focused, idle, and away minutes, the top apps, and time per category. Omit both bounds for today so far.",
            range_schema(),
        ),
        read_only(
            GET_ACTIVE_SESSION,
            "What the user is doing right now: the app session in progress (app, browser domain or editor workspace, window, category, minutes) or the idle/away gap going on, and the last session when nothing is active.",
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        ),
        read_only(
            LIST_APP_USAGE,
            "Time per app for a period, most used first, with the number of sessions. Omit both bounds for today so far.",
            json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": "Start, RFC 3339 with offset (default: local midnight today)." },
                    "to": { "type": "string", "description": "End, RFC 3339 with offset (default: now)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_APP_USAGE, "default": DEFAULT_APP_USAGE }
                },
                "additionalProperties": false
            }),
        ),
        read_only(
            GET_SESSION_DETAIL,
            "One activity session in detail: the windows and URLs seen in it and an excerpt of its captured text. Session ids come from get_activity_timeline and search_activity.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "integer" } },
                "required": ["id"],
                "additionalProperties": false
            }),
        ),
        read_only(
            LIST_CODING_AGENT_SESSIONS,
            "Work the user did with coding agents (Claude Code, Codex, Copilot, Cursor, Antigravity) in a period, newest first. Each entry is one block of a session (a session splits into blocks after an hour of silence or every hour of work): agent, project, title, times, prompt and reply counts, active minutes, and Clovy's short summary when it has one (else the first prompt). Only agents the user reads in Clovy Settings, Activity. Omit both bounds for today so far.",
            json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": "Start, RFC 3339 with offset (default: local midnight today)." },
                    "to": { "type": "string", "description": "End, RFC 3339 with offset (default: now)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_CODING_AGENT_BLOCKS, "default": DEFAULT_CODING_AGENT_BLOCKS }
                },
                "additionalProperties": false
            }),
        ),
        read_only(
            GET_DAY_SUMMARY,
            "The day's summary: headline, narrative, insights, standup (done, in-progress, blockers), workstreams, and hour reports. Omit `date` for today.",
            json!({
                "type": "object",
                "properties": {
                    "date": {
                        "type": "string",
                        "description": "Local date in YYYY-MM-DD format (default: today)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        read_only(
            GET_DAY_PANELS,
            "The numbers next to the day's summary, read from the activity now: focused, idle, and away minutes, minutes per category, top apps, focused minutes per hour, minutes per workstream, recorded meetings (count and minutes), and coding-agent blocks with their active minutes inside the day. Omit `date` for today.",
            json!({
                "type": "object",
                "properties": {
                    "date": {
                        "type": "string",
                        "description": "Local date in YYYY-MM-DD format (default: today)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        read_only(
            GET_DAY_SCHEDULE,
            "When Clovy writes the day summary on its own (local HH:MM) and how it notifies: whether activity notifications are on and the quiet hours during which they wait.",
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        ),
    ]);
    for tool in &mut tools {
        if matches!(
            tool["name"].as_str(),
            Some(
                LIST_APP_USAGE
                    | GET_SESSION_DETAIL
                    | LIST_CODING_AGENT_SESSIONS
                    | GET_DAY_SUMMARY
                    | GET_DAY_PANELS
            )
        ) {
            tool["inputSchema"]["properties"]["cursor"] = json!({"type":"string"});
        }
    }
    tools.extend(reports::descriptors());
    tools
}

/// Runs a known tool. Errors become `isError` tool results.
async fn call(ctx: &ToolCtx<'_>, name: &str, arguments: &Value) -> Result<Value, AppError> {
    let data = ctx.data;
    match name {
        SEARCH_NOTES => search_notes(data, arguments).await,
        GET_NOTE => get_note(data, arguments).await,
        LIST_NOTE_TRANSCRIPTS => list_note_transcripts(data, arguments).await,
        LIST_DICTATIONS => list_dictations(data, arguments).await,
        LIST_MEMORIES => list_memories(data, arguments).await,
        name if is_activity_tool(name) => {
            let (store, settings) = match &data.activity {
                ActivityAccess::Off => return Err(AppError::new(
                    "activity_capture_off",
                    "Activity capture is off. The user can turn it on in Clovy Settings, Activity.",
                )),
                ActivityAccess::On => {
                    return Err(AppError::new(
                        "activity_database_closed",
                        "The activity history is not available right now.",
                    ))
                }
                ActivityAccess::Unavailable(error) => return Err(error.clone()),
                ActivityAccess::Open { store, settings }
                | ActivityAccess::Linked {
                    store, settings, ..
                } => (store, settings),
            };
            if !settings.enabled {
                return Err(AppError::new(
                    "activity_capture_off",
                    "Activity capture is off.",
                ));
            }
            let revision = store
                .data_revision()
                .await
                .map_err(|e| AppError::new("activity_read_failed", e.to_string()))?;
            let value = Box::pin(activity_tool(ctx, store, settings, name, arguments))
                .await
                .map_err(|error| {
                    if arguments.get("cursor").is_some() {
                        pages::restart()
                    } else {
                        error
                    }
                })?;
            if store.data_revision().await.ok() != Some(revision) {
                return Err(AppError::new("activity_changed", "Read the period again."));
            }
            Ok(value)
        }
        _ => Err(AppError::new(
            "mcp_tool_unknown",
            format!("Unknown tool `{name}`."),
        )),
    }
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new("mcp_invalid_arguments", message.into())
}

fn required_text<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, AppError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(format!("`{key}` is required")))
}

fn optional_text<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn bounded(arguments: &Value, key: &str, default: u64, min: u64, max: u64) -> u64 {
    arguments
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(min, max)
}

fn like_pattern(text: &str) -> String {
    format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

/// The first `max` characters, and whether anything was cut.
fn clip(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((end, _)) => (text[..end].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// About `SNIPPET_RADIUS_CHARS` characters on each side of the first
/// case-insensitive match of `needle`; `None` when it does not occur.
fn snippet(text: &str, needle: &str) -> Option<String> {
    let haystack: Vec<char> = text.chars().collect();
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let start = (0..=haystack.len() - needle.len()).find(|&start| {
        needle
            .iter()
            .enumerate()
            .all(|(offset, expected)| lower(haystack[start + offset]) == *expected)
    })?;
    let from = start.saturating_sub(SNIPPET_RADIUS_CHARS);
    let to = (start + needle.len() + SNIPPET_RADIUS_CHARS).min(haystack.len());
    let mut excerpt: String = haystack[from..to].iter().collect();
    excerpt = excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
    if from > 0 {
        excerpt.insert_str(0, "...");
    }
    if to < haystack.len() {
        excerpt.push_str("...");
    }
    Some(excerpt)
}

async fn search_notes(data: &McpData, arguments: &Value) -> Result<Value, AppError> {
    let needle = required_text(arguments, "query")?;
    let limit = bounded(arguments, "limit", 10, 1, 20);
    let pattern = like_pattern(needle);
    let rows = query(&format!(
        "SELECT n.id, n.title, COALESCE(n.edited_content, n.generated_content, '') AS note,
                COALESCE(n.generated_content, '') AS generated,
                COALESCE(hit.text, '') AS transcript, hit.id AS transcript_id, n.created_at, n.updated_at
         FROM notes n LEFT JOIN transcripts hit ON hit.id = (SELECT t.id FROM transcripts t WHERE t.note_id = n.id AND t.text LIKE ? ESCAPE '\\' AND {} ORDER BY t.created_at, t.id LIMIT 1)
         WHERE n.profile = ? AND (
            n.title LIKE ? ESCAPE '\\' OR n.generated_content LIKE ? ESCAPE '\\'
            OR n.edited_content LIKE ? ESCAPE '\\'
            OR EXISTS (SELECT 1 FROM transcripts t WHERE t.note_id = n.id AND t.text LIKE ? ESCAPE '\\' AND {})
         )
         ORDER BY n.updated_at DESC, n.id DESC LIMIT ?", super::notes::AUTHORITATIVE_TRANSCRIPT, super::notes::AUTHORITATIVE_TRANSCRIPT
    ))
    .bind(&pattern)
    .bind(&data.profile)
    .bind(&pattern)
    .bind(&pattern)
    .bind(&pattern)
    .bind(&pattern)
    .bind(limit as i64)
    .fetch_all(&data.notes)
    .await?;
    let notes: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            let title: String = row.get("title");
            let note: String = row.get("note");
            let generated: String = row.get("generated");
            let transcript: String = row.get("transcript");
            let (matched_in, excerpt) = if let Some(excerpt) = snippet(&note, needle) {
                ("note", excerpt)
            } else if let Some(excerpt) = snippet(&generated, needle) {
                ("note", excerpt)
            } else if let Some(excerpt) = snippet(&transcript, needle) {
                ("transcript", excerpt)
            } else if let Some(excerpt) = snippet(&title, needle) {
                ("title", excerpt)
            } else {
                ("transcript", clip(&note, SNIPPET_RADIUS_CHARS * 2).0)
            };
            json!({
                "id": row.get::<String, _>("id"),
                "title": title,
                "snippet": excerpt,
                "matchedIn": matched_in,
                "transcriptId": if matched_in == "transcript" { row.get::<Option<String>, _>("transcript_id") } else { None },
                "createdAt": row.get::<String, _>("created_at"),
                "updatedAt": row.get::<String, _>("updated_at"),
            })
        })
        .collect();
    Ok(json!({ "count": notes.len(), "notes": notes }))
}

async fn get_note(data: &McpData, arguments: &Value) -> Result<Value, AppError> {
    let id = required_text(arguments, "id")?;
    let offset = super::notes::character_offset(arguments, "transcriptOffset")?;
    let row = super::notes::read_note(&data.notes, &data.profile, id).await?;
    let content_offset = super::notes::character_offset(arguments, "contentOffset")?;
    let note: String = row.get("note");
    let (content, content_total, next_content_offset) =
        super::notes::character_page(&note, content_offset, NOTE_CONTENT_MAX_CHARS);
    let content_truncated = content.chars().count() < content_total;
    let transcript = super::notes::authoritative_transcripts(&data.notes, id, &data.profile, 0, -1)
        .await?
        .into_iter()
        .map(|row| row.get::<String, _>("text"))
        .collect::<Vec<_>>()
        .join("\n");
    let total = transcript.chars().count();
    let page: String = transcript
        .chars()
        .skip(offset)
        .take(TRANSCRIPT_PAGE_CHARS)
        .collect();
    let end = offset.saturating_add(TRANSCRIPT_PAGE_CHARS);
    Ok(json!({
        "id": row.get::<String, _>("id"),
        "title": row.get::<String, _>("title"),
        "createdAt": row.get::<String, _>("created_at"),
        "updatedAt": row.get::<String, _>("updated_at"),
        "revision": row.get::<i64, _>("revision"),
        "content": content,
        "contentTruncated": content_truncated,
        "contentOffset": content_offset,
        "contentTotalChars": content_total,
        "nextContentOffset": next_content_offset,
        "transcript": page,
        "transcriptOffset": offset,
        "transcriptTotalChars": total,
        "nextTranscriptOffset": (end < total).then_some(end),
    }))
}

async fn list_note_transcripts(data: &McpData, arguments: &Value) -> Result<Value, AppError> {
    let id = required_text(arguments, "id")?;
    super::notes::read_note(&data.notes, &data.profile, id).await?;
    let offset = super::notes::character_offset(arguments, "offset")?;
    let text_offset = super::notes::character_offset(arguments, "textOffset")?;
    let limit = bounded(arguments, "limit", 20, 1, 50) as usize;
    let sql_offset = i64::try_from(offset).unwrap_or(i64::MAX);
    let rows = super::notes::authoritative_transcripts(
        &data.notes,
        id,
        &data.profile,
        sql_offset,
        (limit + 1) as i64,
    )
    .await?;
    let mut items = Vec::new();
    let mut next_offset = None;
    let mut next_text_offset = None;
    for (index, row) in rows.iter().enumerate().take(limit) {
        let start = if index == 0 { text_offset } else { 0 };
        let (text, total, next) = super::notes::character_page(
            &row.get::<String, _>("text"),
            start,
            TRANSCRIPT_PAGE_CHARS,
        );
        items.push(json!({"id":row.get::<String,_>("id"),"recordingSessionId":row.get::<Option<String>,_>("recording_session_id"),"source":row.get::<Option<String>,_>("source"),"startMs":row.get::<Option<i64>,_>("start_ms"),"endMs":row.get::<Option<i64>,_>("end_ms"),"turnIndex":row.get::<Option<i64>,_>("turn_index"),"status":row.get::<String,_>("status"),"lastError":row.get::<Option<String>,_>("last_error"),"createdAt":row.get::<String,_>("created_at"),"text":text,"textOffset":start,"textTotalChars":total}));
        if let Some(next) = next {
            next_offset = Some(offset.saturating_add(index));
            next_text_offset = Some(next);
            break;
        }
        next_offset = (index + 1 < rows.len()).then_some(offset.saturating_add(index + 1));
    }
    Ok(json!({"items":items,"nextOffset":next_offset,"nextTextOffset":next_text_offset}))
}

async fn list_dictations(data: &McpData, arguments: &Value) -> Result<Value, AppError> {
    let limit = bounded(arguments, "limit", 20, 1, 50);
    let offset = arguments.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let needle = optional_text(arguments, "query");
    let mut tx = data.notes.begin().await?;
    let window = dictation_window(&mut tx, &data.profile, data.now).await?;
    let rows = query(
        "SELECT id, text, language, created_at FROM dictation_history
         WHERE profile = ? AND julianday(created_at) >= julianday(?) AND (? IS NULL OR text LIKE ? ESCAPE '\\')
         ORDER BY julianday(created_at) DESC, rowid DESC LIMIT ? OFFSET ?",
    )
    .bind(&data.profile)
    .bind(&window.available_from)
    .bind(needle)
    .bind(needle.map(like_pattern))
    .bind((limit + 1) as i64)
    .bind(i64::try_from(offset).unwrap_or(i64::MAX))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let has_more = rows.len() as u64 > limit;
    let items: Vec<Value> = rows
        .into_iter()
        .take(limit as usize)
        .map(|row| {
            let (text, truncated) = clip(&row.get::<String, _>("text"), DICTATION_MAX_CHARS);
            json!({
                "id": row.get::<String, _>("id"),
                "text": text,
                "truncated": truncated,
                "language": row.get::<Option<String>, _>("language"),
                "createdAt": row.get::<String, _>("created_at"),
            })
        })
        .collect();
    Ok(json!({
        "count": items.len(),
        "items": items,
        "offset": offset,
        "hasMore": has_more,
        "nextOffset": has_more.then_some(offset + limit),
        "retentionDays": window.retention_days,"availableFrom":window.available_from,
    }))
}

async fn list_memories(data: &McpData, arguments: &Value) -> Result<Value, AppError> {
    if !data.memory_enabled {
        return Err(AppError::new(
            "memory_disabled",
            "Memory is turned off in Clovy Settings.",
        ));
    }
    let project_id = optional_text(arguments, "projectId");
    if let Some(project_id) = project_id {
        let row = query(
            "SELECT memory_disabled FROM folders WHERE id = ? AND profile = ? AND deleted_at IS NULL",
        )
        .bind(project_id)
        .bind(&data.profile)
        .fetch_optional(&data.notes)
        .await?
        .ok_or_else(|| AppError::new("folder_not_found", "Project was not found."))?;
        if row.get::<i64, _>("memory_disabled") != 0 {
            return Err(AppError::new(
                "memory_disabled",
                "Memory is turned off for this project.",
            ));
        }
    }
    let include_global = arguments
        .get("includeGlobal")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let limit = bounded(arguments, "limit", 8, 1, 20) as usize;
    let offset = arguments.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut memories = Repositories::new(data.notes.clone())
        .list_memories(&data.profile, project_id, include_global)
        .await?;
    let enabled_projects: Vec<String> = sqlx::query_scalar::query_scalar(
        "SELECT id FROM folders WHERE profile = ? AND deleted_at IS NULL AND memory_disabled = 0",
    )
    .bind(&data.profile)
    .fetch_all(&data.notes)
    .await?;
    // Filter before counting or paging; a disabled project's memory is not
    // disclosed by a global search and must not consume a page slot.
    memories.retain(|memory| {
        memory
            .folder_id
            .as_ref()
            .map_or(true, |id| enabled_projects.contains(id))
    });
    let has_more = memories.len() > offset.saturating_add(limit);
    let items: Vec<Value> = memories
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|memory| {
            json!({
                "id": memory.id,
                "content": clip(&memory.content, MEMORY_MAX_CHARS).0,
                "createdAt": memory.created_at,
                "updatedAt": memory.updated_at,
                "source": memory.source,
                "projectId": memory.folder_id,
                "scope": if memory.folder_id.is_some() { "project" } else { "global" },
            })
        })
        .collect();
    Ok(json!({
        "count": items.len(),
        "items": items,
        "offset": offset,
        "hasMore": has_more,
        "nextOffset": has_more.then_some(offset + items.len()),
    }))
}

async fn dictation_policy(data: &McpData, name: &str) -> Result<Option<(i64, i64, i64)>, AppError> {
    if !matches!(
        name,
        GET_DAY_PANELS
            | GET_ACTIVITY_REPORT
            | GET_CAPTURE_HEALTH
            | GET_PROJECT_HISTORY
            | GET_ACTIVITY_EVIDENCE
            | GET_FOCUS_PATTERNS
            | GET_CONTEXT_SWITCHES
            | GET_AGENT_PRODUCTIVITY
            | GET_REWORK_ANALYSIS
            | GET_BEHAVIOR_TRENDS
    ) {
        return Ok(None);
    }
    sqlx::query_as::query_as(
        "SELECT days,floor_ms,revision FROM dictation_retention WHERE profile=?",
    )
    .bind(&data.profile)
    .fetch_optional(&data.notes)
    .await
    .map_err(|_| pages::restart())
}

async fn activity_tool(
    ctx: &ToolCtx<'_>,
    store: &ActivityStore,
    settings: &ActivitySettings,
    name: &str,
    arguments: &Value,
) -> Result<Value, AppError> {
    let data = ctx.data;
    if name == GET_DAY_SCHEDULE {
        return Ok(day_schedule(settings));
    }
    let turn = ctx.binding.map(|b| {
        json!([
            b.session_id,
            b.run_id,
            b.data_partition,
            b.surface,
            b.attended,
            format!("{:?}", b.cli),
            format!("{:?}", b.safety_mode)
        ])
    });
    let links = match &data.activity {
        ActivityAccess::Linked {
            scope, bindings, ..
        } => json!([scope.owner(), scope.unavailable(), bindings]),
        _ => Value::Null,
    };
    let policy = dictation_policy(data, name).await?;
    let page = Page::start(
        store,
        settings,
        name,
        arguments,
        data.now,
        json!([data.profile, turn, links, policy]),
    )
    .await?;
    let now = page.now;
    let effective = page.settings(settings, data.now);
    if agent_tools::is_activity_tool(name) {
        return Box::pin(agent_tools::paged(store, &effective, name, arguments, page)).await;
    }
    let result = match name {
        GET_ACTIVITY_STATS => {
            let (from, to) = range(arguments, &SystemZone, now)?;
            let view = agent_tools::view(store, &effective, (from, to), &page).await?;
            let mut value = stats_json(&view.stats);
            value["originExpired"] = json!(view.report.origin_expired);
            value["from"] = json!(local_at(from));
            value["to"] = json!(local_at(to));
            Ok(value)
        }
        GET_ACTIVE_SESSION => active_session(store, settings, &page).await,
        LIST_APP_USAGE => {
            let limit = bounded(arguments, "limit", DEFAULT_APP_USAGE, 1, MAX_APP_USAGE) as usize;
            let result = app_usage(store, &effective, arguments, &page).await?;
            page.finish(result, &[("/apps", limit)])
        }
        GET_SESSION_DETAIL => {
            let result = session_detail(store, &effective, arguments, &page).await?;
            page.finish(
                result,
                &[(
                    "/windows",
                    crate::activity::timeline::db::DETAIL_WINDOWS as usize,
                )],
            )
        }
        LIST_CODING_AGENT_SESSIONS => {
            let limit = bounded(
                arguments,
                "limit",
                DEFAULT_CODING_AGENT_BLOCKS,
                1,
                MAX_CODING_AGENT_BLOCKS,
            ) as usize;
            let result = coding_agent_sessions(store, &effective, arguments, &page).await?;
            page.finish(result, &[("/blocks", limit)])
        }
        GET_DAY_SUMMARY | GET_DAY_PANELS => {
            let mut args = arguments.clone();
            args["date"] = json!(parse_day_argument(arguments, now)?);
            if name == GET_DAY_SUMMARY {
                let result =
                    day_summary(store, settings, &data.profile, &args, data.now, &page).await?;
                page.finish(
                    result,
                    &[
                        ("/workstreams", MAX_DAY_WORKSTREAMS),
                        ("/hourReports", MAX_DAY_HOUR_REPORTS),
                    ],
                )
            } else {
                let result = day_panels(data, store, settings, &args, &page).await?;
                page.finish(result, &[("/panels/workstreams", MAX_DAY_WORKSTREAMS)])
            }
        }
        _ => Box::pin(reports::read(ctx, store, &effective, name, arguments, page)).await,
    }?;
    if dictation_policy(data, name).await? != policy {
        return Err(pages::restart());
    }
    Ok(result)
}

async fn active_session(
    store: &ActivityStore,
    settings: &ActivitySettings,
    page: &Page,
) -> Result<Value, AppError> {
    let now = page.now;
    let view = agent_tools::view(
        store,
        settings,
        (
            now - Duration::hours(ACTIVE_LOOKBACK_HOURS),
            now + Duration::minutes(1),
        ),
        page,
    )
    .await?;
    let active = view.sessions.iter().rev().find(|session| session.active);
    let ongoing_gap = view.gaps.iter().rev().find(|gap| gap.ongoing);
    Ok(json!({
        "now": local_at(now),
        "session": active.map(session_json),
        "ongoingGap": ongoing_gap.map(gap_json),
        "lastSession": if active.is_none() { view.sessions.last().map(session_json) } else { None },
    }))
}

async fn app_usage(
    store: &ActivityStore,
    settings: &ActivitySettings,
    arguments: &Value,
    page: &Page,
) -> Result<Value, AppError> {
    let now = page.now;
    let (from, to) = range(arguments, &SystemZone, now)?;

    let view = agent_tools::view(store, settings, (from, to), page).await?;
    let mut apps: Vec<(String, i64, u32)> = Vec::new();
    let mut owned = std::collections::HashMap::<i64, i64>::new();
    for &(id, a, b) in &view.report.owned {
        *owned.entry(id).or_default() += b - a;
    }
    for session in &view.sessions {
        let ms = owned.get(&session.id).copied().unwrap_or_default();
        if ms == 0 {
            continue;
        }
        match apps.iter_mut().find(|(app, _, _)| *app == session.app_name) {
            Some((_, total, sessions)) => {
                *total += ms;
                *sessions += 1;
            }
            None => apps.push((session.app_name.clone(), ms, 1)),
        }
    }
    apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let total_apps = apps.len();
    Ok(json!({
        "from": local_at(from),
        "to": local_at(to),
        "apps": apps.iter().map(|(app, ms, sessions)| json!({
            "app": app,
            "minutes": minutes(*ms),
            "sessions": sessions,
        })).collect::<Vec<_>>(),
        "totalApps": total_apps,

    }))
}

async fn session_detail(
    store: &ActivityStore,
    settings: &ActivitySettings,
    arguments: &Value,
    page: &Page,
) -> Result<Value, AppError> {
    let now = page.now;
    let id = arguments
        .get("id")
        .and_then(Value::as_i64)
        .ok_or_else(|| invalid("`id` must be a session id"))?;
    let missing = || {
        AppError::new(
            "activity_session_not_found",
            "This session is not in the activity history.",
        )
    };
    let detail = detail_at(store, settings, id, now, Some(page.cut))
        .await
        .map_err(|error| AppError::new("activity_session_failed", error.to_string()))?
        .ok_or_else(missing)?;
    let windows: Vec<Value> = detail
        .windows
        .iter()
        .map(|window| {
            json!({
                "windowTitle": window.window_title,
                "url": window.browser_url,
                "firstSeenAt": local(&window.first_seen_at),
                "lastSeenAt": local(&window.last_seen_at),
                "frames": window.frame_count,
            })
        })
        .collect();
    Ok(json!({
        "session": session_json(&detail.session),
        "windows": windows,
        "textExcerpt": detail.text_excerpt,
    }))
}

/// Coding-agent blocks overlapping the period, newest first, from the
/// sources still turned on and within the retention period.
async fn coding_agent_sessions(
    store: &ActivityStore,
    settings: &ActivitySettings,
    arguments: &Value,
    page: &Page,
) -> Result<Value, AppError> {
    let now = page.now;
    let (from, to) = range(arguments, &SystemZone, now)?;
    let floor = retention_floor(settings, now);
    let mut blocks = store
        .enabled_coding_agent_blocks_between(&settings.coding_agents, from.max(floor), to)
        .await
        .map_err(|error| AppError::new("coding_agents_read_failed", error.to_string()))?;
    blocks.retain(|b| {
        crate::activity::store::parse_time(&b.started_at).is_some_and(|at| at >= floor)
    });
    blocks.retain(|b| b.id <= page.cut.blocks);
    blocks.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    let total = blocks.len();
    Ok(json!({
        "from": local_at(from),
        "to": local_at(to),
        "blocks": blocks.iter().map(|block| json!({
            "id": block.id,
            "agent": block.source.display_name(),
            "source": block.source.as_str(),
            "sessionId": block.session_id,
            "project": block.project,
            "title": block.title,
            "startedAt": local(&block.started_at),
            "endedAt": local(&block.ended_at),
            "activeMinutes": minutes(block.active_seconds * 1000),
            "prompts": block.prompt_count,
            "replies": block.reply_count,
            "state": block.state.as_str(),
            "summary": block.summary,
            "firstPrompt": if block.summary.is_none() { block.first_prompt.as_deref() } else { None },
        })).collect::<Vec<_>>(),
        "totalBlocks": total,

    }))
}

fn parse_day_argument(arguments: &Value, now: DateTime<Utc>) -> Result<NaiveDate, AppError> {
    match arguments.get("date") {
        None | Some(Value::Null) => Ok(now.with_timezone(&Local).date_naive()),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(now.with_timezone(&Local).date_naive())
            } else {
                NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
                    .map_err(|_| invalid("`date` must be a valid date in YYYY-MM-DD format"))
            }
        }
        Some(_) => Err(invalid("`date` must be a string in YYYY-MM-DD format")),
    }
}

/// Whether `day` ends before the retention floor: its activity is gone.
fn past_retention(settings: &ActivitySettings, day: NaiveDate, now: DateTime<Utc>) -> bool {
    day < settings
        .floor(crate::activity::settings::Layer::Daily, now)
        .with_timezone(&Local)
        .date_naive()
}

async fn day_summary(
    store: &ActivityStore,
    settings: &ActivitySettings,
    profile: &str,
    arguments: &Value,
    now: DateTime<Utc>,
    page: &Page,
) -> Result<Value, AppError> {
    let target_date = parse_day_argument(arguments, now)?;
    let day_key = target_date.format("%Y-%m-%d").to_string();

    if past_retention(settings, target_date, now) {
        return Ok(json!({
            "date": day_key,
            "state": "past_retention",
            "reason": "The requested date is past the activity retention period.",
            "summary": Value::Null,
            "workstreams": [],
            "hourReports": [],
            "totalWorkstreams": 0,
            "totalHourReports": 0,
            "truncated": false,
        }));
    }

    use crate::activity::settings::Layer;
    if let Some((from, to)) =
        crate::day_intelligence::schedule::day_bounds(&SystemZone, target_date)
    {
        if from < retention_floor(settings, now).max(settings.floor(Layer::Daily, now)) {
            let view = crate::activity::timeline::summary_view(
                store,
                settings,
                from,
                to,
                now,
                Layer::Daily,
            )
            .await
            .map_err(|e| AppError::new("activity_day_summary_failed", e.to_string()))?;
            return Ok(
                json!({"date":day_key,"state":"origin_expired","originExpired":true,"foregroundMs":view.report.foreground_ms,
                "summary":Value::Null,"workstreams":[],"hourReports":[],"totalWorkstreams":0,"totalHourReports":0,"truncated":false}),
            );
        }
    }
    // Apply the same partition, policy and revision gate as Today before
    // reading stored text. Reuse the existing empty response contract.
    if !crate::day_intelligence::db::history_matches(
        store,
        &day_key,
        &pipeline::policy(settings, profile),
    )
    .await
    .map_err(|error| AppError::new("activity_day_summary_failed", error.to_string()))?
    {
        return Ok(json!({
            "date":day_key, "state":"not_generated",
            "reason":"No current summary is available in this scope.",
            "summary":Value::Null,"workstreams":[],"hourReports":[],
            "totalWorkstreams":0,"totalHourReports":0,"truncated":false
        }));
    }

    let summary = crate::day_intelligence::db::summary_through(store, &day_key, page.cut.summaries)
        .await
        .map_err(|error| AppError::new("activity_day_summary_failed", error.to_string()))?;
    let workstreams =
        crate::day_intelligence::db::workstreams_through(store, &day_key, page.cut.stream_hours)
            .await
            .map_err(|error| AppError::new("activity_day_summary_failed", error.to_string()))?;
    let hour_reports =
        crate::day_intelligence::db::hour_reports_through(store, &day_key, page.cut.hour_reports)
            .await
            .map_err(|error| AppError::new("activity_day_summary_failed", error.to_string()))?;

    let mut summary_value = json!(summary);
    if summary_value.is_object() {
        summary_value["truncated"] = json!(false);
    }
    let workstreams_json:Vec<_>=workstreams.into_iter().filter(|w|w.id<=page.cut.streams).map(|ws|{
        let hours=ws.hours.iter().map(|h|json!({"hour":h.hour,"minutes":h.minutes,"seconds":h.seconds,"note":h.note,
            "periods":h.periods,"locatedMinutes":h.located_minutes,"locatedSeconds":h.located_seconds,"truncated":false})).collect::<Vec<_>>();
        json!({"id":ws.id,"title":ws.title,"summary":ws.summary,"minutes":ws.minutes,"seconds":ws.seconds,"hours":hours,"truncated":false})
    }).collect();
    let total_workstreams = workstreams_json.len();
    let total_reports = hour_reports.len();
    let reports_json:Vec<_>=hour_reports.into_iter().map(|hr|{
        let activities=hr.activities.iter().map(|a|json!({"description":a.description,"minutes":a.minutes,
            "seconds":a.seconds.unwrap_or_else(||a.minutes*60),"periods":a.periods,"truncated":false})).collect::<Vec<_>>();
        json!({"hour":hr.hour,"startedAt":hr.started_at,"endedAt":hr.ended_at,"activeMinutes":hr.active_minutes,
            "summary":hr.summary,"activities":activities,"provider":hr.provider,"generatedAt":hr.generated_at,"truncated":false})
    }).collect();
    let has_summary = !summary_value.is_null();

    let mut result = json!({
        "date": day_key,
        "state": if has_summary { "ready" } else { "not_generated" },
        "summary": summary_value,
        "workstreams": workstreams_json,
        "hourReports": reports_json,
        "totalWorkstreams": total_workstreams,
        "totalHourReports": total_reports,
        "truncated": false,
    });
    if !has_summary {
        result["reason"] = json!("No summary has been generated for this date yet.");
    }
    Ok(result)
}

/// The day view's sources for one MCP message: meetings from the open data
/// partition (ADR-0059), coding-agent blocks of the sources turned on, none
/// before the retention floor.
struct McpDaySources<'a> {
    notes: &'a SqlitePool,
    profile: &'a str,
    floor: DateTime<Utc>,
    now: DateTime<Utc>,
}

impl DaySources for McpDaySources<'_> {
    fn partition(&self) -> String {
        self.profile.to_owned()
    }
    fn dictations<'a>(
        &'a self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        zone: &'a dyn LocalZone,
    ) -> BoxFuture<'a, Vec<crate::day_intelligence::sources::DictationNote>> {
        Box::pin(crate::day_intelligence::sources::dictations_between(
            self.notes,
            self.profile,
            from,
            to,
            zone,
            self.now,
        ))
    }
    fn meetings<'a>(
        &'a self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        zone: &'a dyn LocalZone,
    ) -> BoxFuture<'a, Vec<MeetingNote>> {
        Box::pin(meetings_between(
            self.notes,
            self.profile,
            from,
            to,
            zone,
            self.now,
        ))
    }

    fn coding_blocks<'a>(
        &'a self,
        store: &'a ActivityStore,
        enabled: &'a CodingAgentSources,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        zone: &'a dyn LocalZone,
    ) -> BoxFuture<'a, Vec<CodingBlock>> {
        Box::pin(coding_blocks_between(
            store,
            enabled,
            from.max(self.floor),
            to,
            zone,
        ))
    }

    /// Only generation waits for ingestion; the panels never ask.
    fn coding_agents_read_until(&self, _until: DateTime<Utc>) -> bool {
        true
    }
}

/// The summary's panels (`pipeline::day_view`), as the "Today" view draws
/// them, in minutes.
async fn day_panels(
    data: &McpData,
    store: &ActivityStore,
    settings: &ActivitySettings,
    arguments: &Value,
    page: &Page,
) -> Result<Value, AppError> {
    let day = parse_day_argument(arguments, data.now)?;
    let day_key = day.format("%Y-%m-%d").to_string();
    if past_retention(settings, day, data.now) {
        return Ok(json!({
            "date": day_key,
            "state": "past_retention",
            "reason": "The requested date is past the activity retention period.",
            "panels": Value::Null,
        }));
    }
    let sources = McpDaySources {
        notes: &data.notes,
        profile: &data.profile,
        floor: retention_floor(settings, data.now),
        now: data.now,
    };
    let context = ReadContext {
        store,
        settings,
        sources: &sources,
        zone: &SystemZone,
        now: data.now,
    };
    let (_, _, _, mut panels) = pipeline::day_view(&context, day)
        .await
        .map_err(|error| AppError::new("activity_day_panels_failed", error.to_string()))?;
    let mut totals = stats_json(&TimelineStatsDto {
        focused_ms: panels.focused_ms,
        idle_ms: panels.idle_ms,
        away_ms: panels.away_ms,
        top_apps: panels.top_apps,
        categories: panels.categories,
    });
    panels.workstreams.retain(|w| w.id <= page.cut.streams);
    let total_workstreams = panels.workstreams.len();
    totals["dictationCount"] = json!(panels.dictation_count);
    totals["originExpired"] = json!(panels.measurement.origin_expired);
    totals["hours"] = json!(panels
        .hours
        .iter()
        .map(|hour| json!({ "hour": hour.hour, "focusedMinutes": minutes(hour.focused_ms) }))
        .collect::<Vec<_>>());
    totals["workstreams"] = json!(panels
        .workstreams
        .iter()
        .map(|workstream| json!({
            "id": workstream.id,
            "title": workstream.title,
            "minutes": workstream.minutes,
            "seconds": workstream.seconds,
        }))
        .collect::<Vec<_>>());
    totals["totalWorkstreams"] = json!(total_workstreams);
    totals["meetings"] = json!({
        "count": panels.meeting_count,
        "minutes": minutes(panels.meeting_ms),
    });
    totals["codingAgents"] = json!({
        "blocks": panels.coding_agent_blocks,
        "activeMinutes": minutes(panels.coding_agent_active_seconds * 1000),
    });
    Ok(json!({
        "date": day_key,
        "state": "ready",
        "panels": totals,
        "truncated": total_workstreams > MAX_DAY_WORKSTREAMS,
    }))
}

/// When the day summary is written and how activity notifications behave
/// (Settings, Activity).
fn day_schedule(settings: &ActivitySettings) -> Value {
    let quiet = &settings.notifications.quiet_hours;
    json!({
        "summaryTime": settings.day_summary.time,
        "notifications": {
            "enabled": settings.notifications.enabled,
            "quietHours": {
                "enabled": quiet.enabled,
                "start": quiet.start,
                "end": quiet.end,
            },
        },
    })
}
