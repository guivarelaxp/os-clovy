//! The encrypted activity database, `activity.sqlite3`.
//!
//! A SQLite file separate from `notes.sqlite3`, encrypted with SQLCipher
//! under a random 32-byte key kept in the Keychain (`key.rs`). This module is
//! the only code that opens it; later slices (timeline, ingestion, summaries)
//! read and advance it through the API below. Schema, cursor, and retention
//! rules are documented in `docs/activity-capture.md`.
//!
//! Timestamps are RFC 3339 UTC with microseconds and a `Z` suffix, so string
//! comparison in SQL matches chronological order.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::query::query;
use sqlx::row::Row;
use sqlx_sqlite::{
    SqliteAutoVacuum, SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool,
    SqlitePoolOptions, SqliteRow,
};
use zeroize::Zeroizing;

use super::key::{generate_key_hex, is_valid_key_hex, ActivityKeyStore, KeyStoreError};
use super::settings::{ActivitySettings, Layer};

pub const ACTIVITY_DB_FILE: &str = "activity.sqlite3";
/// The processing-cursor consumer the retention rule honors: the timeline ETL.
pub const TIMELINE_CONSUMER: &str = "timeline";
/// Pages reclaimed per retention sweep. Small enough that the sweep never
/// stalls a capture write for long.
const INCREMENTAL_VACUUM_PAGES: i64 = 500;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Capture writes, the timeline ETL transaction, and timeline/agent reads can
/// overlap; SQLite still serializes the writers (WAL, busy timeout).
const MAX_CONNECTIONS: u32 = 4;
// A negative cache_size is in KiB. SQLite allocates pages on demand per connection.
const CACHE_SIZE_KIB: i64 = -16_384;
/// SQLite's primary result code for "file is not a database", which is how
/// SQLCipher reports a wrong key.
const SQLITE_NOTADB: &str = "26";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the activity database exists but its key is missing from the Keychain")]
    KeyMissing,
    #[error("the activity database could not be decrypted with the stored key")]
    KeyRejected,
    #[error("this build has no SQLCipher; activity is never stored unencrypted")]
    CipherUnavailable,
    #[error("the activity database was written by a newer Clovy (schema {0})")]
    NewerSchema(i64),
    #[error("the activity database schema history does not match this build: {0}")]
    SchemaMismatch(String),
    #[error(transparent)]
    Keychain(#[from] KeyStoreError),
    #[error("activity database: {0}")]
    Sql(#[from] sqlx::Error),
    #[error("activity database file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TextSource {
    Accessibility,
    Ocr,
    /// Neither path produced text (an empty window); app and title still count.
    None,
}

impl TextSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TextSource::Accessibility => "accessibility",
            TextSource::Ocr => "ocr",
            TextSource::None => "none",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "accessibility" => TextSource::Accessibility,
            "ocr" => TextSource::Ocr,
            _ => TextSource::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InputEventKind {
    Click,
    Key,
    AppSwitch,
    WindowFocus,
    Clipboard,
}

impl InputEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InputEventKind::Click => "click",
            InputEventKind::Key => "key",
            InputEventKind::AppSwitch => "app_switch",
            InputEventKind::WindowFocus => "window_focus",
            InputEventKind::Clipboard => "clipboard",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "click" => InputEventKind::Click,
            "key" => InputEventKind::Key,
            "app_switch" => InputEventKind::AppSwitch,
            "window_focus" => InputEventKind::WindowFocus,
            "clipboard" => InputEventKind::Clipboard,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PauseReason {
    Manual,
    WorkHours,
    LowDisk,
    ProtectedVideo,
}

impl PauseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            PauseReason::Manual => "manual",
            PauseReason::WorkHours => "work_hours",
            PauseReason::LowDisk => "low_disk",
            PauseReason::ProtectedVideo => "protected_video",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "manual" => PauseReason::Manual,
            "work_hours" => PauseReason::WorkHours,
            "low_disk" => PauseReason::LowDisk,
            "protected_video" => PauseReason::ProtectedVideo,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFrame {
    pub captured_at: DateTime<Utc>,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub text_source: TextSource,
    pub text: Option<String>,
    pub input_idle_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSecondaryFrame {
    pub captured_at: DateTime<Utc>,
    pub display_id: Option<u32>,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub text_source: TextSource,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewInputEvent {
    pub occurred_at: DateTime<Utc>,
    pub kind: InputEventKind,
    pub app_name: Option<String>,
    /// Events of one kind coalesced within a capture tick.
    pub count: u32,
    /// Redacted clipboard text; `None` for every other kind (schema-enforced).
    pub clipboard_text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredFrame {
    pub id: i64,
    pub captured_at: String,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub text_source: TextSource,
    pub text_id: Option<i64>,
    pub text: Option<String>,
    pub input_idle_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSecondaryFrame {
    pub id: i64,
    pub captured_at: String,
    pub display_id: Option<i64>,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    pub text_source: TextSource,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredInputEvent {
    pub id: i64,
    pub occurred_at: String,
    pub kind: InputEventKind,
    pub app_name: Option<String>,
    pub count: i64,
    pub clipboard_text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredPause {
    pub id: i64,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub reason: PauseReason,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessingCursor {
    pub consumer: String,
    /// Highest `frames.id` the consumer has fully processed (0 = none).
    pub last_frame_id: i64,
    pub last_frame_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    pub frames: u64,
    pub secondary_frames: u64,
    pub input_events: u64,
    pub pauses: u64,
    pub texts: u64,
    pub timeline_sessions: u64,
    pub timeline_gaps: u64,
    pub search_documents: u64,
    pub derived: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugExport {
    pub path: PathBuf,
    pub frames: usize,
    pub secondary_frames: usize,
    pub input_events: usize,
    pub pauses: usize,
    pub coding_agent_blocks: usize,
}

struct ActivityMigration {
    version: i64,
    name: &'static str,
    statements: &'static [&'static str],
}

/// Append-only, like the main catalog: never edit or reorder an entry; add a
/// new version instead.
const MIGRATIONS: &[ActivityMigration] = &[
    ActivityMigration {
    version: 1,
    name: "activity_capture",
    statements: &[
        // Deduplicated text bodies; frames point at them. Consecutive ticks of
        // an unchanged window share one row.
        "CREATE TABLE frame_texts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            hash TEXT NOT NULL UNIQUE,
            text TEXT NOT NULL
        )",
        // One row per 2 s tick of the focused window. AUTOINCREMENT so ids are
        // never reused after retention: the processing cursor relies on it.
        "CREATE TABLE frames (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            captured_at TEXT NOT NULL,
            app_name TEXT NOT NULL,
            bundle_id TEXT,
            window_title TEXT,
            browser_url TEXT,
            text_source TEXT NOT NULL CHECK (text_source IN ('accessibility', 'ocr', 'none')),
            text_id INTEGER REFERENCES frame_texts(id)
        )",
        "CREATE INDEX idx_frames_captured_at ON frames(captured_at)",
        "CREATE INDEX idx_frames_text_id ON frames(text_id)",
        // Context samples of other displays (~10 s). Never part of a session.
        "CREATE TABLE secondary_frames (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            captured_at TEXT NOT NULL,
            display_id INTEGER,
            app_name TEXT NOT NULL,
            bundle_id TEXT,
            window_title TEXT,
            browser_url TEXT,
            text_source TEXT NOT NULL CHECK (text_source IN ('accessibility', 'ocr', 'none')),
            text_id INTEGER REFERENCES frame_texts(id)
        )",
        "CREATE INDEX idx_secondary_frames_captured_at ON secondary_frames(captured_at)",
        "CREATE INDEX idx_secondary_frames_text_id ON secondary_frames(text_id)",
        // Input without content: only clipboard rows may carry (redacted) text.
        "CREATE TABLE input_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            occurred_at TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('click', 'key', 'app_switch', 'window_focus', 'clipboard')),
            app_name TEXT,
            count INTEGER NOT NULL DEFAULT 1 CHECK (count >= 1),
            clipboard_text TEXT,
            CHECK (kind = 'clipboard' OR clipboard_text IS NULL)
        )",
        "CREATE INDEX idx_input_events_occurred_at ON input_events(occurred_at)",
        // Capture pauses with their reason, for timeline gap classification.
        "CREATE TABLE pauses (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            started_at TEXT NOT NULL,
            ended_at TEXT,
            reason TEXT NOT NULL CHECK (reason IN ('manual', 'work_hours', 'low_disk', 'protected_video'))
        )",
        "CREATE INDEX idx_pauses_started_at ON pauses(started_at)",
        // How far each consumer (the timeline ETL) has processed frames.
        // Retention never deletes past it.
        "CREATE TABLE processing_cursor (
            consumer TEXT PRIMARY KEY,
            last_frame_id INTEGER NOT NULL DEFAULT 0,
            last_frame_at TEXT,
            updated_at TEXT NOT NULL
        )",
    ],
    },
    ActivityMigration {
        version: 2,
        name: "activity_timeline",
        statements: &[
            // Sessions the timeline ETL derives from frames (`activity::timeline`).
            // At most one row is `active`: the session still being extended.
            "CREATE TABLE timeline_sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                app_name TEXT NOT NULL,
                bundle_id TEXT,
                context_kind TEXT CHECK (context_kind IN ('domain', 'workspace')),
                context TEXT,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
                first_frame_id INTEGER NOT NULL,
                last_frame_id INTEGER NOT NULL,
                frame_count INTEGER NOT NULL,
                idle_frame_count INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL CHECK (status IN ('active', 'closed')),
                category TEXT NOT NULL CHECK (category IN ('coding', 'code_review', 'meeting',
                    'communication', 'design', 'documentation', 'planning', 'deployment_devops',
                    'research', 'idle_personal')),
                confidence REAL NOT NULL DEFAULT 0,
                meeting_audio INTEGER NOT NULL DEFAULT 0,
                -- rowid range of the session's documents in timeline_search
                -- (inserted while it is open, so contiguous).
                search_rowid_first INTEGER,
                search_rowid_last INTEGER,
                CHECK ((context_kind IS NULL) = (context IS NULL))
            )",
            "CREATE INDEX idx_timeline_sessions_started_at ON timeline_sessions(started_at)",
            "CREATE INDEX idx_timeline_sessions_ended_at ON timeline_sessions(ended_at)",
            "CREATE UNIQUE INDEX idx_timeline_sessions_one_active ON timeline_sessions(status)
                WHERE status = 'active'",
            // Window titles and URLs seen in a session, for its detail view.
            "CREATE TABLE timeline_session_windows (
                session_id INTEGER NOT NULL REFERENCES timeline_sessions(id) ON DELETE CASCADE,
                window_title TEXT NOT NULL DEFAULT '',
                browser_url TEXT NOT NULL DEFAULT '',
                first_seen_at TEXT NOT NULL,
                last_seen_at TEXT NOT NULL,
                frame_count INTEGER NOT NULL,
                PRIMARY KEY (session_id, window_title, browser_url)
            )",
            // Intervals over 5 minutes without useful frames; never inside a session.
            "CREATE TABLE timeline_gaps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                duration_ms INTEGER NOT NULL CHECK (duration_ms > 0),
                kind TEXT NOT NULL CHECK (kind IN ('idle', 'sleep', 'paused')),
                pause_reason TEXT CHECK (pause_reason IN ('manual', 'work_hours', 'low_disk',
                    'protected_video')),
                CHECK ((kind = 'paused') = (pause_reason IS NOT NULL))
            )",
            "CREATE INDEX idx_timeline_gaps_started_at ON timeline_gaps(started_at)",
            "CREATE INDEX idx_timeline_gaps_ended_at ON timeline_gaps(ended_at)",
            // The ETL's resumable state (open session, last frame, open search
            // document), written in the same transaction as the cursor.
            "CREATE TABLE timeline_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                state_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )",
            // Full-text search over what was on screen: one document per window
            // segment (same title and URL, at most 5 minutes) of a session.
            "CREATE VIRTUAL TABLE timeline_search USING fts5(
                window_title,
                browser_url,
                body,
                session_id UNINDEXED,
                seen_at UNINDEXED,
                tokenize = 'unicode61 remove_diacritics 2'
            )",
        ],
    },
    // Coding-agent blocks (`crate::coding_agents`): one row per block of a
    // session read from a local agent's transcript, keyed by its start.
    ActivityMigration {
        version: 3,
        name: "coding_agent_blocks",
        statements: &[
            "CREATE TABLE coding_agent_blocks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source TEXT NOT NULL CHECK (source IN ('claude_code', 'codex', 'copilot_cli', 'copilot_vscode', 'cursor', 'cursor_cli', 'antigravity')),
                session_id TEXT NOT NULL,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                cwd TEXT,
                project TEXT,
                title TEXT,
                first_prompt TEXT,
                prompt_count INTEGER NOT NULL DEFAULT 0,
                reply_count INTEGER NOT NULL DEFAULT 0,
                active_seconds INTEGER NOT NULL DEFAULT 0,
                transcript TEXT NOT NULL,
                state TEXT NOT NULL CHECK (state IN ('live', 'sealed', 'summarized')),
                sealed_at TEXT,
                summary TEXT,
                summary_source TEXT,
                summarized_at TEXT,
                summary_attempts INTEGER NOT NULL DEFAULT 0,
                summary_error TEXT,
                next_attempt_at TEXT,
                updated_at TEXT NOT NULL,
                UNIQUE (source, session_id, started_at),
                CHECK (state = 'live' OR sealed_at IS NOT NULL),
                CHECK (state <> 'summarized' OR summary IS NOT NULL)
            )",
            "CREATE INDEX idx_coding_agent_blocks_started_at ON coding_agent_blocks(started_at)",
            "CREATE INDEX idx_coding_agent_blocks_ended_at ON coding_agent_blocks(ended_at)",
            "CREATE INDEX idx_coding_agent_blocks_state ON coding_agent_blocks(state)",
        ],
    },
    // Day intelligence (`crate::day_intelligence`, docs/day-intelligence.md):
    // hour reports, the day's workstreams, day summaries, and the scheduler's
    // attempt bookkeeping. Days and hours are local ("YYYY-MM-DD",
    // "YYYY-MM-DDTHH"); `started_at`/`ended_at` are the UTC bounds.
    ActivityMigration {
        version: 4,
        name: "day_intelligence",
        statements: &[
            "CREATE TABLE day_hour_reports (
                hour TEXT PRIMARY KEY,
                day TEXT NOT NULL,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                active_minutes INTEGER NOT NULL CHECK (active_minutes >= 0),
                summary TEXT NOT NULL,
                activities_json TEXT NOT NULL,
                distilled TEXT NOT NULL,
                distill_json TEXT NOT NULL,
                locale TEXT NOT NULL,
                provider TEXT NOT NULL,
                generated_at TEXT NOT NULL,
                -- set once the hour is part of the day's workstreams
                folded_at TEXT
            )",
            "CREATE INDEX idx_day_hour_reports_day ON day_hour_reports(day)",
            // Workstreams only grow: a later hour appends a row to
            // day_workstream_hours (and may refresh the summary of the one
            // workstream it joins); titles and other workstreams never change.
            "CREATE TABLE day_workstreams (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                day TEXT NOT NULL,
                title TEXT NOT NULL,
                summary TEXT NOT NULL,
                first_hour TEXT NOT NULL,
                last_hour TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )",
            "CREATE INDEX idx_day_workstreams_day ON day_workstreams(day)",
            "CREATE TABLE day_workstream_hours (
                workstream_id INTEGER NOT NULL REFERENCES day_workstreams(id) ON DELETE CASCADE,
                hour TEXT NOT NULL,
                minutes INTEGER NOT NULL CHECK (minutes >= 0),
                note TEXT NOT NULL,
                PRIMARY KEY (workstream_id, hour)
            )",
            "CREATE TABLE day_summaries (
                day TEXT PRIMARY KEY,
                headline TEXT NOT NULL,
                narrative TEXT NOT NULL,
                insights_json TEXT NOT NULL,
                standup_json TEXT NOT NULL,
                hours_covered INTEGER NOT NULL,
                locale TEXT NOT NULL,
                provider TEXT NOT NULL,
                trigger TEXT NOT NULL CHECK (trigger IN ('scheduled', 'manual')),
                generated_at TEXT NOT NULL
            )",
            // One row per unit of scheduled work ('hour:<hour>', 'fold:<hour>',
            // 'auto:<day>'): retries back off and stop after a few failures.
            "CREATE TABLE day_intelligence_runs (
                key TEXT PRIMARY KEY,
                attempts INTEGER NOT NULL,
                outcome TEXT NOT NULL CHECK (outcome IN ('ok', 'failed', 'empty')),
                last_error TEXT,
                next_attempt_at TEXT,
                updated_at TEXT NOT NULL
            )",
        ],
    },
    // Where a workstream's hour was located: `{periods: [{startedAt, endedAt}],
    // locatedMinutes}` (UTC bounds of the measured sessions its activities
    // named, and the minutes those activities cover). NULL: only the hour is
    // known (rows written before this migration, or no activity named one).
    ActivityMigration {
        version: 5,
        name: "day_workstream_periods",
        statements: &["ALTER TABLE day_workstream_hours ADD COLUMN periods_json TEXT"],
    },
    ActivityMigration {
        version: 6,
        name: "frame_input_idle",
        statements: &["ALTER TABLE frames ADD COLUMN input_idle_ms INTEGER NULL"],
    },
    ActivityMigration {
        version: 7,
        name: "capture_health",
        statements: &[
            "CREATE TABLE IF NOT EXISTS capture_intervals(
                id INTEGER PRIMARY KEY, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
                source TEXT NOT NULL, reason TEXT NOT NULL, level TEXT,
                content INTEGER NOT NULL, reduced INTEGER NOT NULL, clock_ms INTEGER NOT NULL,
                CHECK(end_ms>=start_ms))",
            "CREATE INDEX IF NOT EXISTS capture_intervals_end ON capture_intervals(end_ms)",
            "CREATE INDEX IF NOT EXISTS capture_breaks ON capture_intervals(start_ms) WHERE level IS NULL",
            "CREATE TABLE IF NOT EXISTS frame_documents(
                frame_id INTEGER PRIMARY KEY REFERENCES frames(id) ON DELETE CASCADE,
                document_ref TEXT NOT NULL, project_root TEXT)",
        ],
    },
    ActivityMigration {
        version:8, name:"parallel_presence", statements:&[
            "CREATE TABLE IF NOT EXISTS parallel_intervals(
                id INTEGER PRIMARY KEY,start_ms INTEGER NOT NULL,end_ms INTEGER NOT NULL,
                app_name TEXT NOT NULL,bundle_id TEXT NOT NULL,
                signal TEXT NOT NULL CHECK(signal IN ('visibility','output','microphone')),
                state TEXT NOT NULL CHECK(state IN ('visible','hidden','active','unavailable','inactive')),
                CHECK(end_ms>=start_ms), UNIQUE(start_ms,signal,app_name,bundle_id))",
            "CREATE INDEX IF NOT EXISTS parallel_end ON parallel_intervals(end_ms)",
            "CREATE TABLE IF NOT EXISTS timeline_gap_evidence(
                gap_id INTEGER PRIMARY KEY REFERENCES timeline_gaps(id) ON DELETE CASCADE,
                kind TEXT NOT NULL)",
        ],
    },
    ActivityMigration {
        version: 9, name:"activity_objectives", statements:&[
            "CREATE TABLE IF NOT EXISTS activity_revisions(
                id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT NOT NULL,
                from_ms INTEGER NOT NULL, to_ms INTEGER NOT NULL,
                target INTEGER, edit TEXT)",
            "CREATE UNIQUE INDEX IF NOT EXISTS activity_inverse ON activity_revisions(target) WHERE action='undo'",
            "CREATE TABLE IF NOT EXISTS activity_intents(
                id INTEGER PRIMARY KEY AUTOINCREMENT,label TEXT NOT NULL,start_ms INTEGER NOT NULL,
                deadline INTEGER,end_ms INTEGER,reason TEXT,absent_ms INTEGER,sleep_ms INTEGER,resume_ms INTEGER NOT NULL)",
            "CREATE UNIQUE INDEX IF NOT EXISTS one_activity_intent ON activity_intents((1)) WHERE end_ms IS NULL",
            "CREATE TABLE IF NOT EXISTS activity_folders(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT NOT NULL UNIQUE)",
            "CREATE TABLE IF NOT EXISTS activity_stale(kind TEXT NOT NULL, item TEXT NOT NULL, generated TEXT NOT NULL,
                revision INTEGER NOT NULL,PRIMARY KEY(kind,item))",
        ],
    },
    ActivityMigration{
        version:10,name:"day_activity_reviews", statements:&[
            "CREATE TABLE IF NOT EXISTS activity_goals(
                profile TEXT NOT NULL,tag TEXT NOT NULL,goal TEXT NOT NULL,PRIMARY KEY(profile,tag))",
            "CREATE TABLE IF NOT EXISTS activity_reviews(
                profile TEXT NOT NULL,reference TEXT NOT NULL,day TEXT NOT NULL,
                revision INTEGER NOT NULL, prediction TEXT,previous TEXT,expected TEXT,
                prior_available INTEGER NOT NULL,abstained INTEGER NOT NULL,
                PRIMARY KEY(profile,reference))",
            "CREATE INDEX IF NOT EXISTS reviews_by_day ON activity_reviews(profile,day)",
        ],
    },
    ActivityMigration {
        version:11,name:"retained_activity", statements:&[
            "CREATE TABLE IF NOT EXISTS retained_spans(
                start_ms INTEGER NOT NULL,end_ms INTEGER NOT NULL,policy TEXT NOT NULL,
                PRIMARY KEY(start_ms,end_ms,policy))",
            "CREATE INDEX IF NOT EXISTS retained_end ON retained_spans(end_ms)",
            "CREATE TABLE IF NOT EXISTS activity_removals(
                revision INTEGER PRIMARY KEY, start_ms INTEGER NOT NULL,end_ms INTEGER NOT NULL)",
            "CREATE TABLE IF NOT EXISTS project_facts(
                id TEXT PRIMARY KEY,owner TEXT NOT NULL,project TEXT NOT NULL,kind TEXT NOT NULL,
                certainty TEXT NOT NULL,start_ms INTEGER NOT NULL,end_ms INTEGER NOT NULL,
                policy TEXT NOT NULL,revision INTEGER NOT NULL)",
            "CREATE INDEX IF NOT EXISTS project_period ON project_facts(owner,project,end_ms)",
            "CREATE TABLE IF NOT EXISTS fact_dependencies(
                fact TEXT NOT NULL REFERENCES project_facts(id) ON DELETE CASCADE,
                source TEXT NOT NULL,evidence TEXT NOT NULL,PRIMARY KEY(fact,source,evidence))",
            "CREATE INDEX IF NOT EXISTS facts_by_source ON fact_dependencies(source,evidence,fact)",
            "INSERT INTO timeline_search(timeline_search,rank) VALUES('secure-delete',1)",
            "CREATE TABLE IF NOT EXISTS activity_identity(id INTEGER PRIMARY KEY CHECK(id=1), salt TEXT NOT NULL)",
            "INSERT OR IGNORE INTO activity_identity VALUES(1,lower(hex(randomblob(32))))",
        ],
    },
    ActivityMigration {
        version: 12,
        name: "trace_exchange",
        statements: &[
            "CREATE TABLE IF NOT EXISTS trace_batches(
                id TEXT PRIMARY KEY,source TEXT NOT NULL CHECK(source='trace-0.2.1'),
                device TEXT NOT NULL,from_ms INTEGER NOT NULL,to_ms INTEGER NOT NULL)",
            "CREATE TABLE IF NOT EXISTS trace_spans(
                batch TEXT NOT NULL REFERENCES trace_batches(id) ON DELETE CASCADE,
                start_ms INTEGER NOT NULL,end_ms INTEGER NOT NULL CHECK(end_ms>start_ms),
                identity TEXT NOT NULL,app TEXT NOT NULL,PRIMARY KEY(batch,start_ms,end_ms))",
            "CREATE INDEX IF NOT EXISTS trace_period ON trace_spans(end_ms,start_ms)",
            "CREATE TABLE IF NOT EXISTS trace_generation(id INTEGER PRIMARY KEY CHECK(id=1),revision INTEGER NOT NULL)",
            "INSERT OR IGNORE INTO trace_generation VALUES(1,0)",
            "CREATE TRIGGER IF NOT EXISTS trace_added AFTER INSERT ON trace_batches BEGIN UPDATE trace_generation SET revision=revision+1; END",
            "CREATE TRIGGER IF NOT EXISTS trace_removed AFTER DELETE ON trace_batches BEGIN UPDATE trace_generation SET revision=revision+1; END",
        ],
    },
];

pub fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Reads an RFC 3339 timestamp (any offset, surrounding whitespace ignored)
/// as UTC: the stored [`timestamp`] format and the ones agents write.
pub fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.trim())
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

fn text_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_not_a_database(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(database) => {
            database.code().as_deref() == Some(SQLITE_NOTADB)
                || database.message().contains("file is not a database")
        }
        _ => false,
    }
}

fn classify(error: sqlx::Error) -> StoreError {
    if is_not_a_database(&error) {
        StoreError::KeyRejected
    } else {
        StoreError::Sql(error)
    }
}

/// Paths SQLite may leave next to the database (WAL mode).
fn database_files(path: &Path) -> [PathBuf; 3] {
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    let shm = PathBuf::from(format!("{}-shm", path.display()));
    [path.to_path_buf(), wal, shm]
}

/// Fails unless the linked SQLite is SQLCipher. Checked on an in-memory
/// connection before the file is touched, so a build without SQLCipher can
/// never create a plaintext activity file.
async fn ensure_cipher_available() -> Result<(), StoreError> {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")?;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let version = query("PRAGMA cipher_version")
        .fetch_optional(&pool)
        .await?
        .map(|row| row.get::<String, _>(0));
    crate::db::close_sqlite_pool(&pool).await;
    match version {
        Some(version) if !version.trim().is_empty() => Ok(()),
        _ => Err(StoreError::CipherUnavailable),
    }
}

#[derive(Clone)]
pub struct ActivityStore {
    pool: SqlitePool,
}

impl ActivityStore {
    /// A status read must never create a database, mint a key, migrate, or
    /// install a writable pool in the capture engine.
    pub(super) async fn read_existing(
        path: &Path,
        keys: &dyn ActivityKeyStore,
    ) -> Result<Option<Self>, StoreError> {
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure_cipher_available().await?;
        let key = keys.load()?.ok_or(StoreError::KeyMissing)?;
        if !is_valid_key_hex(&key) {
            return Err(StoreError::KeyRejected);
        }
        let pragma = Zeroizing::new(format!("\"x'{}'\"", key.as_str()));
        let options = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .pragma("key", pragma.as_str().to_owned())
            .busy_timeout(BUSY_TIMEOUT);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(classify)?;
        let mut connection = pool.acquire().await?;
        if migration_count(&mut connection).await? != MIGRATIONS.len() {
            return Err(StoreError::SchemaMismatch(
                "Activity history requires migration".into(),
            ));
        }
        drop(connection);
        Ok(Some(Self { pool }))
    }

    /// Opens (or creates) the database. A missing key with an existing file
    /// is `KeyMissing`: nothing is deleted and no new key is minted, so the
    /// user decides through `recreate`.
    pub async fn open(path: &Path, keys: &dyn ActivityKeyStore) -> Result<Self, StoreError> {
        ensure_cipher_available().await?;
        let key = match keys.load()? {
            Some(key) if is_valid_key_hex(&key) => key,
            Some(_) => return Err(StoreError::KeyRejected),
            None if path.exists() => return Err(StoreError::KeyMissing),
            None => {
                let key = generate_key_hex();
                keys.store(&key)?;
                key
            }
        };
        Self::connect(path, &key).await
    }

    /// User-confirmed reset after a lost key: deletes the unreadable file and
    /// its WAL, drops the old key, and starts an empty database.
    pub async fn recreate(path: &Path, keys: &dyn ActivityKeyStore) -> Result<Self, StoreError> {
        ensure_cipher_available().await?;
        for file in database_files(path) {
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        keys.delete()?;
        Self::open(path, keys).await
    }

    async fn connect(path: &Path, key_hex: &str) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Raw-key form: SQLCipher uses the 32 bytes directly, skipping KDF.
        let key_pragma = Zeroizing::new(format!("\"x'{key_hex}'\""));
        let runtime_options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .pragma("key", key_pragma.as_str().to_owned())
            .pragma("secure_delete", "ON")
            .pragma("cache_size", CACHE_SIZE_KIB.to_string())
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT);
        let pool = SqlitePoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .connect_with(
                runtime_options
                    .clone()
                    .auto_vacuum(SqliteAutoVacuum::Incremental),
            )
            .await
            .map_err(classify)?;
        // Assigning auto_vacuum needs a write lock even on an incremental database.
        // Only the bootstrap connection should set it.
        pool.set_connect_options(runtime_options);
        if let Err(error) = migrate(&pool).await {
            crate::db::close_sqlite_pool(&pool).await;
            return Err(error);
        }
        Ok(Self { pool })
    }

    pub async fn close(&self) {
        crate::db::close_sqlite_pool(&self.pool).await;
    }

    /// For the slices that keep their own tables in this database: the
    /// timeline (`timeline::db`), coding agents (`crate::coding_agents::store`),
    /// and day intelligence (`crate::day_intelligence::db`).
    pub(crate) fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn insert_frame(&self, frame: &NewFrame) -> Result<i64, StoreError> {
        let mut tx = self.pool.begin().await?;
        let id = Self::frame_on(&mut tx, frame).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub(super) async fn frame_on(
        tx: &mut SqliteConnection,
        frame: &NewFrame,
    ) -> Result<i64, StoreError> {
        let text_id = upsert_text(tx, frame.text.as_deref()).await?;
        let id = query(
            "INSERT INTO frames
                (captured_at, app_name, bundle_id, window_title, browser_url, text_source, text_id, input_idle_ms)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(timestamp(frame.captured_at))
        .bind(&frame.app_name)
        .bind(&frame.bundle_id)
        .bind(&frame.window_title)
        .bind(&frame.browser_url)
        .bind(frame.text_source.as_str())
        .bind(text_id)
        .bind(frame.input_idle_ms.and_then(|idle| i64::try_from(idle).ok()))
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();

        Ok(id)
    }

    pub async fn insert_secondary_frame(
        &self,
        frame: &NewSecondaryFrame,
    ) -> Result<i64, StoreError> {
        let mut tx = self.pool.begin().await?;
        let id = Self::secondary_on(&mut tx, frame).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub(super) async fn secondary_on(
        tx: &mut SqliteConnection,
        frame: &NewSecondaryFrame,
    ) -> Result<i64, StoreError> {
        let text_id = upsert_text(tx, frame.text.as_deref()).await?;
        let id = query(
            "INSERT INTO secondary_frames
                (captured_at, display_id, app_name, bundle_id, window_title, browser_url, text_source, text_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(timestamp(frame.captured_at))
        .bind(frame.display_id.map(i64::from))
        .bind(&frame.app_name)
        .bind(&frame.bundle_id)
        .bind(&frame.window_title)
        .bind(&frame.browser_url)
        .bind(frame.text_source.as_str())
        .bind(text_id)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();

        Ok(id)
    }

    pub async fn insert_input_events(&self, events: &[NewInputEvent]) -> Result<(), StoreError> {
        if events.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        Self::events_on(&mut tx, events).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn events_on(
        tx: &mut SqliteConnection,
        events: &[NewInputEvent],
    ) -> Result<(), StoreError> {
        for event in events {
            query(
                "INSERT INTO input_events (occurred_at, kind, app_name, count, clipboard_text)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(timestamp(event.occurred_at))
            .bind(event.kind.as_str())
            .bind(&event.app_name)
            .bind(i64::from(event.count.max(1)))
            .bind(&event.clipboard_text)
            .execute(&mut *tx)
            .await?;
        }

        Ok(())
    }

    pub async fn open_pause(
        &self,
        reason: PauseReason,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        Ok(
            query("INSERT INTO pauses (started_at, reason) VALUES (?, ?)")
                .bind(timestamp(at))
                .bind(reason.as_str())
                .execute(&self.pool)
                .await?
                .last_insert_rowid(),
        )
    }

    pub async fn close_pause(&self, id: i64, at: DateTime<Utc>) -> Result<(), StoreError> {
        query("UPDATE pauses SET ended_at = ? WHERE id = ? AND ended_at IS NULL")
            .bind(timestamp(at))
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Closes pauses a previous process left open (crash, quit while paused)
    /// at the time this process starts capturing again.
    pub async fn close_open_pauses(&self, at: DateTime<Utc>) -> Result<(), StoreError> {
        query("UPDATE pauses SET ended_at = ? WHERE ended_at IS NULL")
            .bind(timestamp(at))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn latest_visible_frame(
        &self,
        settings: &ActivitySettings,
        now: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        use futures_util::TryStreamExt;
        let mut rows = query(
            "SELECT captured_at, app_name, bundle_id, browser_url FROM frames
             WHERE captured_at BETWEEN ? AND ? ORDER BY captured_at DESC, id DESC",
        )
        .bind(timestamp(settings.detail_floor(now)))
        .bind(timestamp(now))
        .fetch(&self.pool);
        while let Some(row) = rows.try_next().await? {
            if !super::timeline::session_excluded(
                row.try_get(1)?,
                row.try_get(2)?,
                None,
                row.try_get(3)?,
                settings,
            ) {
                return Ok(Some(row.try_get(0)?));
            }
        }
        Ok(None)
    }

    pub async fn latest_frame_at(&self) -> Result<Option<String>, StoreError> {
        Ok(
            query("SELECT captured_at FROM frames ORDER BY id DESC LIMIT 1")
                .fetch_optional(&self.pool)
                .await?
                .map(|row| row.get(0)),
        )
    }

    /// Frames with `id > after_id`, oldest first: the timeline's read path.
    pub async fn frames_after(
        &self,
        after_id: i64,
        limit: u32,
    ) -> Result<Vec<StoredFrame>, StoreError> {
        let rows = query(
            "SELECT f.id, f.captured_at, f.app_name, f.bundle_id, f.window_title, f.browser_url,
                    f.text_source, f.text_id, t.text, f.input_idle_ms
             FROM frames f LEFT JOIN frame_texts t ON t.id = f.text_id
             WHERE f.id > ? ORDER BY f.id LIMIT ?",
        )
        .bind(after_id)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(stored_frame).collect())
    }

    pub async fn secondary_frames_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<StoredSecondaryFrame>, StoreError> {
        let rows = query(
            "SELECT s.id, s.captured_at, s.display_id, s.app_name, s.bundle_id, s.window_title,
                    s.browser_url, s.text_source, t.text
             FROM secondary_frames s LEFT JOIN frame_texts t ON t.id = s.text_id
             WHERE s.captured_at >= ? AND s.captured_at < ? ORDER BY s.id",
        )
        .bind(timestamp(from))
        .bind(timestamp(to))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(stored_secondary_frame).collect())
    }

    pub async fn input_events_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<StoredInputEvent>, StoreError> {
        let rows = query(
            "SELECT id, occurred_at, kind, app_name, count, clipboard_text FROM input_events
             WHERE occurred_at >= ? AND occurred_at < ? ORDER BY id",
        )
        .bind(timestamp(from))
        .bind(timestamp(to))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().filter_map(stored_input_event).collect())
    }

    /// Pauses overlapping `[from, to)`, including one still open.
    pub async fn pauses_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<StoredPause>, StoreError> {
        let rows = query(
            "SELECT id, started_at, ended_at, reason FROM pauses
             WHERE started_at < ? AND (ended_at IS NULL OR ended_at >= ?) ORDER BY id",
        )
        .bind(timestamp(to))
        .bind(timestamp(from))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().filter_map(stored_pause).collect())
    }

    pub async fn processing_cursor(&self, consumer: &str) -> Result<ProcessingCursor, StoreError> {
        let row =
            query("SELECT last_frame_id, last_frame_at FROM processing_cursor WHERE consumer = ?")
                .bind(consumer)
                .fetch_optional(&self.pool)
                .await?;
        Ok(ProcessingCursor {
            consumer: consumer.to_string(),
            last_frame_id: row.as_ref().map_or(0, |row| row.get(0)),
            last_frame_at: row.and_then(|row| row.get(1)),
        })
    }

    /// Records that `consumer` processed every frame up to `last_frame_id`
    /// (captured at `last_frame_at`). Never moves backwards.
    pub async fn advance_processing_cursor(
        &self,
        consumer: &str,
        last_frame_id: i64,
        last_frame_at: DateTime<Utc>,
    ) -> Result<ProcessingCursor, StoreError> {
        let mut conn = self.pool.acquire().await?;
        advance_cursor_on(&mut conn, consumer, last_frame_id, last_frame_at).await?;
        drop(conn);
        self.processing_cursor(consumer).await
    }

    pub(crate) async fn data_revision(&self) -> Result<i64, StoreError> {
        Ok(query("SELECT coalesce(max(id),0) FROM activity_revisions")
            .fetch_one(&self.pool)
            .await?
            .get(0))
    }
    pub async fn retention_impact(
        &self,
        current: &ActivitySettings,
        next: &ActivitySettings,
        now: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut affected = 0;
        for layer in Layer::ALL {
            let lo = current.floor(layer, now);
            let hi = next.floor(layer, now);
            if hi <= lo {
                continue;
            }
            let statement=match layer {
                Layer::Raw=>"SELECT COUNT(*) FROM (SELECT captured_at FROM frames UNION ALL SELECT captured_at FROM secondary_frames UNION ALL SELECT occurred_at FROM input_events UNION ALL SELECT started_at FROM coding_agent_blocks) WHERE captured_at>=? AND captured_at<?",
                Layer::Project=>"SELECT COUNT(*) FROM project_facts WHERE end_ms>? AND start_ms<?",
                Layer::Daily=>"SELECT count(DISTINCT date(at,'unixepoch','localtime')) FROM
                    (SELECT start_ms/1000 AS at FROM retained_spans UNION ALL SELECT unixepoch(started_at) FROM timeline_sessions UNION ALL SELECT unixepoch(day) FROM day_summaries)
                    WHERE at*1000>=? AND at*1000<?",
                Layer::Monthly=>"SELECT count(DISTINCT strftime('%Y-%m',at,'unixepoch','localtime')) FROM
                    (SELECT start_ms/1000 AS at FROM retained_spans UNION ALL SELECT unixepoch(started_at) FROM timeline_sessions)
                    WHERE at*1000>=? AND at*1000<?",
                Layer::Structured=>"SELECT COUNT(*) FROM (SELECT start_ms,end_ms FROM retained_spans UNION ALL
                    SELECT unixepoch(started_at)*1000,unixepoch(ended_at)*1000 FROM timeline_sessions)
                    WHERE end_ms>? AND start_ms<?",
            };
            let q = query(statement);
            let q = if layer == Layer::Raw {
                q.bind(timestamp(lo)).bind(timestamp(hi))
            } else {
                q.bind(lo.timestamp_millis()).bind(hi.timestamp_millis())
            };
            affected += q.fetch_one(&self.pool).await?.get::<i64, _>(0);
        }
        // Imported intervals expire at the earlier of the two detail limits.
        // Count each affected interval once even if both limits change.
        let lo = current.detail_floor(now);
        let hi = next.detail_floor(now);
        if hi > lo {
            affected += query("SELECT count(*) FROM trace_spans WHERE end_ms>? AND start_ms<?")
                .bind(lo.timestamp_millis())
                .bind(hi.timestamp_millis())
                .fetch_one(&self.pool)
                .await?
                .get::<i64, _>(0);
        }
        Ok(affected)
    }

    #[cfg(test)]
    pub(crate) async fn prune(
        &self,
        now: DateTime<Utc>,
        retention_days: u32,
    ) -> Result<PruneReport, StoreError> {
        self.prune_batch(
            now,
            &ActivitySettings {
                retention_days,
                ..Default::default()
            },
        )
        .await
    }

    /// Commit each batch separately. A crash or a busy writer leaves the
    /// remaining rows eligible on the next pass. Never advance an ETL cursor.
    pub async fn sweep(
        &self,
        now: DateTime<Utc>,
        settings: &ActivitySettings,
    ) -> Result<(), StoreError> {
        loop {
            let r = self.prune_batch(now, settings).await?;
            if [
                r.frames,
                r.secondary_frames,
                r.input_events,
                r.texts,
                r.pauses,
                r.timeline_sessions,
                r.timeline_gaps,
                r.search_documents,
                r.derived,
            ]
            .into_iter()
            .max()
            .unwrap_or(0)
                < 1024
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        Ok(())
    }
    async fn prune_batch(
        &self,
        now: DateTime<Utc>,
        settings: &ActivitySettings,
    ) -> Result<PruneReport, StoreError> {
        let raw = settings.floor(Layer::Raw, now);
        let detail = settings.detail_floor(now);
        let cutoff = timestamp(raw);
        let keep = [Layer::Structured, Layer::Daily, Layer::Monthly]
            .map(|l| settings.floor(l, now))
            .into_iter()
            .min()
            .unwrap_or(raw);
        let cursor = self.processing_cursor(TIMELINE_CONSUMER).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let pending = query("SELECT 1 FROM frames WHERE id>? AND captured_at<? LIMIT 1")
            .bind(cursor.last_frame_id)
            .bind(&cutoff)
            .fetch_optional(&mut *tx)
            .await?
            .is_some();
        let bound = if pending {
            cursor
                .last_frame_at
                .as_ref()
                .filter(|_| cursor.last_frame_id > 0)
                .map(|t| t.min(&cutoff))
        } else {
            Some(&cutoff)
        };
        query("UPDATE timeline_sessions SET status='closed' WHERE status='active' AND ended_at<?")
            .bind(timestamp(detail))
            .execute(&mut *tx)
            .await?;
        // Keep only authorized time spans. No app, category, session id,
        // document, title or text (including digests of the original).
        let expired=query("SELECT id,started_at,ended_at,app_name,bundle_id,context_kind,context FROM timeline_sessions
             WHERE status='closed' AND started_at<? ORDER BY id LIMIT 1024")
             .bind(timestamp(detail)).fetch_all(&mut *tx).await?;
        let policy = settings.evidence_policy();
        let mut ids = vec![];
        for r in expired {
            let id = r.get::<i64, _>(0);
            ids.push(id);
            if keep >= detail || r.get::<&str, _>(2) <= timestamp(keep).as_str() {
                continue;
            }
            let domain = (r.get::<Option<&str>, _>(5) == Some("domain"))
                .then(|| r.get::<Option<&str>, _>(6))
                .flatten();
            if super::timeline::session_excluded(r.get(3), r.get(4), domain, None, settings) {
                continue;
            }
            if !settings.ignored_domains.is_empty()
                && query("SELECT browser_url FROM timeline_session_windows WHERE session_id=?")
                    .bind(id)
                    .fetch_all(&mut *tx)
                    .await?
                    .iter()
                    .any(|w| {
                        super::filter::url_matches_domains(w.get(0), &settings.ignored_domains)
                    })
            {
                continue;
            }
            if let (Some(a), Some(b)) = (parse_time(r.get(1)), parse_time(r.get(2))) {
                query("INSERT OR IGNORE INTO retained_spans VALUES(?,?,?)")
                    .bind(a.max(keep).timestamp_millis())
                    .bind(b.timestamp_millis())
                    .bind(&policy)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let ids = serde_json::json!(ids).to_string();
        let search_documents=query("DELETE FROM timeline_search WHERE rowid IN
            (SELECT rowid FROM timeline_search WHERE seen_at<? LIMIT 1024) OR session_id IN (SELECT value FROM json_each(?))")
            .bind(timestamp(detail)).bind(&ids).execute(&mut *tx).await?.rows_affected();
        let timeline_sessions =
            query("DELETE FROM timeline_sessions WHERE id IN (SELECT value FROM json_each(?))")
                .bind(ids)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        let frames=query("DELETE FROM frames WHERE id IN (SELECT id FROM frames WHERE id<=? AND captured_at<? LIMIT 1024)")
            .bind(cursor.last_frame_id).bind(&cutoff).execute(&mut *tx).await?.rows_affected();
        let secondary_frames=query("DELETE FROM secondary_frames WHERE id IN (SELECT id FROM secondary_frames WHERE captured_at<? LIMIT 1024)")
            .bind(bound).execute(&mut *tx).await?.rows_affected();
        let input_events=query("DELETE FROM input_events WHERE id IN (SELECT id FROM input_events WHERE occurred_at<? LIMIT 1024)")
            .bind(bound).execute(&mut *tx).await?.rows_affected();
        let pauses = query(
            "DELETE FROM pauses WHERE id IN (SELECT id FROM pauses WHERE ended_at<? LIMIT 1024)",
        )
        .bind(bound)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let texts=query("DELETE FROM frame_texts WHERE id IN (SELECT id FROM frame_texts t WHERE
            NOT EXISTS (SELECT 1 FROM frames WHERE text_id=t.id) AND NOT EXISTS(SELECT 1 FROM secondary_frames WHERE text_id=t.id) LIMIT 1024)")
            .execute(&mut *tx).await?.rows_affected();
        let timeline_gaps=query("DELETE FROM timeline_gaps WHERE id IN (SELECT id FROM timeline_gaps WHERE ended_at<? LIMIT 1024)")
            .bind(timestamp(settings.floor(Layer::Structured,now))).execute(&mut *tx).await?.rows_affected();
        let mut derived = 0;
        for (statement,at) in [
            ("DELETE FROM trace_spans WHERE rowid IN (SELECT rowid FROM trace_spans WHERE end_ms<=? LIMIT 1024)",detail),
            ("UPDATE trace_spans SET start_ms=?1 WHERE start_ms<?1 AND end_ms>?1",detail),
            ("DELETE FROM trace_batches WHERE rowid IN (SELECT rowid FROM trace_batches WHERE from_ms<? AND NOT EXISTS(SELECT 1 FROM trace_spans WHERE batch=trace_batches.id) LIMIT 1024)",detail),
            ("DELETE FROM parallel_intervals WHERE id IN (SELECT id FROM parallel_intervals WHERE start_ms<? LIMIT 1024)",detail),
            ("DELETE FROM capture_intervals WHERE id IN (SELECT id FROM capture_intervals WHERE end_ms<? LIMIT 1024)",keep),
            ("DELETE FROM activity_intents WHERE rowid IN (SELECT rowid FROM activity_intents WHERE end_ms<? LIMIT 1024)",detail),
            ("UPDATE activity_revisions SET edit=NULL WHERE rowid IN (SELECT rowid FROM activity_revisions WHERE edit IS NOT NULL AND from_ms<? AND to_ms<9223372036854775807 LIMIT 1024)",detail),
            ("DELETE FROM retained_spans WHERE rowid IN (SELECT rowid FROM retained_spans WHERE end_ms<=? LIMIT 1024)",keep),
            ("DELETE FROM project_facts WHERE rowid IN (SELECT rowid FROM project_facts WHERE end_ms<=? LIMIT 1024)",settings.floor(Layer::Project,now)),
        ] {derived+=query(statement).bind(at.timestamp_millis()).execute(&mut *tx).await?.rows_affected();}
        derived+=query("DELETE FROM coding_agent_blocks WHERE id IN (SELECT id FROM coding_agent_blocks WHERE started_at<? LIMIT 1024)").bind(timestamp(detail)).execute(&mut *tx).await?.rows_affected();
        let day = detail
            .max(settings.floor(Layer::Daily, now))
            .with_timezone(&chrono::Local)
            .date_naive();
        for table in [
            "day_hour_reports",
            "day_workstreams",
            "day_summaries",
            "activity_reviews",
        ] {
            derived+=query(&format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE day<=? LIMIT 1024)"))
                .bind(day.to_string()).execute(&mut *tx).await?.rows_affected();
        }
        // A closed session can still leave its last window in resumable state.
        if let Some(row) = query("SELECT state_json FROM timeline_state WHERE id=1")
            .fetch_optional(&mut *tx)
            .await?
        {
            let mut state: super::timeline::db::EtlState =
                serde_json::from_str(row.get(0)).unwrap_or_default();
            if state
                .builder
                .last_frame
                .as_ref()
                .is_some_and(|f| f.at < detail)
            {
                state.builder.open = None;
                state.open_row_id = None;
                state.builder.last_frame = None;
                state.doc = None;
                query("UPDATE timeline_state SET state_json=? WHERE id=1")
                    .bind(serde_json::json!(state).to_string())
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        let report = PruneReport {
            frames,
            secondary_frames,
            input_events,
            pauses,
            texts,
            timeline_sessions,
            timeline_gaps,
            search_documents,
            derived,
        };
        if report != PruneReport::default() {
            query(&format!(
                "PRAGMA incremental_vacuum({INCREMENTAL_VACUUM_PAGES})"
            ))
            .execute(&self.pool)
            .await?;
        }
        Ok(report)
    }

    /// Debug builds only (the caller enforces it): writes the newest rows to a
    /// readable JSON file in `dir`, plus the `extra` sections (the timeline's
    /// tables). The key is never part of the output.
    pub async fn debug_export(
        &self,
        dir: &Path,
        now: DateTime<Utc>,
        limit: u32,
        settings: &ActivitySettings,
        valid: impl Fn() -> bool,
    ) -> Result<DebugExport, StoreError> {
        // Use only the public, authorized projection for derived data.
        // Never dump resumable ETL state, prompts or provider output.
        let revision = self.data_revision().await?;
        let epoch = settings.floor(Layer::Raw, now);
        let far = now + chrono::Duration::milliseconds(1);
        let view =
            super::timeline::timeline_view(self, settings, settings.detail_floor(now), far, now)
                .await?;
        let allowed = |app: &str, bundle: Option<&str>, url: Option<&str>| {
            !super::timeline::session_excluded(app, bundle, None, url, settings)
        };
        let fields = &settings.capture_fields;
        let contextual = settings.capture_level >= super::settings::CaptureLevel::Contextual;
        let content = settings.capture_level >= super::settings::CaptureLevel::Intelligent
            && fields.text
            && fields.ocr;
        let frames = {
            let mut rows = query(
                "SELECT f.id, f.captured_at, f.app_name, f.bundle_id, f.window_title, f.browser_url,
                        f.text_source, f.text_id, t.text, f.input_idle_ms
                 FROM frames f LEFT JOIN frame_texts t ON t.id = f.text_id
                 WHERE f.captured_at>=? AND f.captured_at<? ORDER BY f.id DESC LIMIT ?",
            ).bind(timestamp(epoch)).bind(timestamp(far))
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(stored_frame)
            .collect::<Vec<_>>();
            rows.retain(|r| {
                allowed(
                    &r.app_name,
                    r.bundle_id.as_deref(),
                    r.browser_url.as_deref(),
                )
            });
            for r in &mut rows {
                if !content {
                    r.text_id = None;
                    r.text = None
                }
                if !contextual || !fields.title {
                    r.window_title = None
                }
                if !contextual || !fields.url {
                    r.browser_url = None
                }
            }
            rows.reverse();
            rows
        };
        let mut secondary_frames = self.secondary_frames_between(epoch, far).await?;
        secondary_frames.retain(|r| {
            allowed(
                &r.app_name,
                r.bundle_id.as_deref(),
                r.browser_url.as_deref(),
            )
        });
        for r in &mut secondary_frames {
            if !content {
                r.text = None
            }
            if !contextual || !fields.title {
                r.window_title = None
            }
            if !contextual || !fields.url {
                r.browser_url = None
            }
        }
        let mut input_events = self.input_events_between(epoch, far).await?;
        input_events.retain(|r| allowed(r.app_name.as_deref().unwrap_or_default(), None, None));
        for r in &mut input_events {
            if !content || !fields.clipboard || !settings.ignored_domains.is_empty() {
                r.clipboard_text = None
            }
        }
        let pauses = self.pauses_between(epoch, far).await?;
        let mut coding_agent_blocks = self
            .enabled_coding_agent_blocks_between(
                &settings.coding_agents,
                settings.detail_floor(now),
                far,
            )
            .await?;
        coding_agent_blocks.retain(|b| {
            parse_time(&b.started_at).is_some_and(|at| at >= settings.detail_floor(now))
        });
        let cursor = self.processing_cursor(TIMELINE_CONSUMER).await?;
        let schema_version: i64 = query("SELECT COALESCE(MAX(version), 0) FROM schema_migrations")
            .fetch_one(&self.pool)
            .await?
            .get(0);

        let body = serde_json::json!({
            "timelineSessions":view.sessions.into_iter().rev().take(limit as usize).collect::<Vec<_>>(),
            "timelineGaps":view.gaps.into_iter().rev().take(limit as usize).collect::<Vec<_>>(),
            "exportedAt": timestamp(now),
            "database": ACTIVITY_DB_FILE,
            "schemaVersion": schema_version,
            "processingCursor": cursor,
            "frames": frames,
            "secondaryFrames": secondary_frames,
            "inputEvents": input_events,
            "pauses": pauses,
            "codingAgentBlocks": coding_agent_blocks,
        });
        if revision != self.data_revision().await? || !valid() {
            return Err(std::io::Error::other("Activity changed during export").into());
        }
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!(
            "activity-debug-export-{}.json",
            now.format("%Y%m%dT%H%M%S%.3fZ")
        ));
        let serialized = serde_json::to_vec_pretty(&body)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        std::fs::write(&path, serialized)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(DebugExport {
            path,
            frames: frames.len(),
            secondary_frames: secondary_frames.len(),
            input_events: input_events.len(),
            pauses: pauses.len(),
            coding_agent_blocks: coding_agent_blocks.len(),
        })
    }

    #[cfg(test)]
    async fn text_row_count(&self) -> Result<i64, StoreError> {
        Ok(query("SELECT count(*) FROM frame_texts")
            .fetch_one(&self.pool)
            .await?
            .get(0))
    }
}

async fn upsert_text(
    conn: &mut SqliteConnection,
    text: Option<&str>,
) -> Result<Option<i64>, StoreError> {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return Ok(None);
    };
    let hash = text_hash(text);
    query("INSERT INTO frame_texts (hash, text) VALUES (?, ?) ON CONFLICT(hash) DO NOTHING")
        .bind(&hash)
        .bind(text)
        .execute(&mut *conn)
        .await?;
    let id: i64 = query("SELECT id FROM frame_texts WHERE hash = ?")
        .bind(&hash)
        .fetch_one(&mut *conn)
        .await?
        .get(0);
    Ok(Some(id))
}

/// The cursor upsert, shared with the timeline ETL so it can advance the
/// cursor inside the transaction that writes the sessions. Never moves back.
pub(in crate::activity) async fn advance_cursor_on(
    conn: &mut SqliteConnection,
    consumer: &str,
    last_frame_id: i64,
    last_frame_at: DateTime<Utc>,
) -> Result<(), StoreError> {
    query(
        "INSERT INTO processing_cursor (consumer, last_frame_id, last_frame_at, updated_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(consumer) DO UPDATE SET
            last_frame_id = excluded.last_frame_id,
            last_frame_at = excluded.last_frame_at,
            updated_at = excluded.updated_at
         WHERE excluded.last_frame_id > processing_cursor.last_frame_id",
    )
    .bind(consumer)
    .bind(last_frame_id)
    .bind(timestamp(last_frame_at))
    .bind(timestamp(Utc::now()))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn migration_count(connection: &mut SqliteConnection) -> Result<usize, StoreError> {
    let applied = sqlx::query_as::query_as::<_, (i64, String)>(
        "SELECT version, name FROM schema_migrations ORDER BY version",
    )
    .fetch_all(connection)
    .await?;
    for (index, (version, name)) in applied.iter().enumerate() {
        match MIGRATIONS.get(index) {
            Some(known) if known.version == *version && known.name == name => {}
            Some(known) => {
                return Err(StoreError::SchemaMismatch(format!(
                    "expected {} {}, found {version} {name}",
                    known.version, known.name
                )))
            }
            None => return Err(StoreError::NewerSchema(*version)),
        }
    }
    Ok(applied.len())
}

async fn migrate(pool: &SqlitePool) -> Result<(), StoreError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(classify)?;
    query(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
        )",
    )
    .execute(&mut *tx)
    .await
    .map_err(classify)?;
    let applied = migration_count(&mut tx).await?;
    for migration in &MIGRATIONS[applied..] {
        for statement in migration.statements {
            query(statement).execute(&mut *tx).await?;
        }
        query("INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)")
            .bind(migration.version)
            .bind(migration.name)
            .bind(timestamp(Utc::now()))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

fn stored_frame(row: &SqliteRow) -> StoredFrame {
    StoredFrame {
        id: row.get(0),
        captured_at: row.get(1),
        app_name: row.get(2),
        bundle_id: row.get(3),
        window_title: row.get(4),
        browser_url: row.get(5),
        text_source: TextSource::parse(row.get::<&str, _>(6)),
        text_id: row.get(7),
        text: row.get(8),
        input_idle_ms: row
            .get::<Option<i64>, _>(9)
            .and_then(|idle| u64::try_from(idle).ok()),
    }
}

fn stored_secondary_frame(row: &SqliteRow) -> StoredSecondaryFrame {
    StoredSecondaryFrame {
        id: row.get(0),
        captured_at: row.get(1),
        display_id: row.get(2),
        app_name: row.get(3),
        bundle_id: row.get(4),
        window_title: row.get(5),
        browser_url: row.get(6),
        text_source: TextSource::parse(row.get::<&str, _>(7)),
        text: row.get(8),
    }
}

fn stored_input_event(row: &SqliteRow) -> Option<StoredInputEvent> {
    Some(StoredInputEvent {
        id: row.get(0),
        occurred_at: row.get(1),
        kind: InputEventKind::parse(row.get::<&str, _>(2))?,
        app_name: row.get(3),
        count: row.get(4),
        clipboard_text: row.get(5),
    })
}

fn stored_pause(row: &SqliteRow) -> Option<StoredPause> {
    Some(StoredPause {
        id: row.get(0),
        started_at: row.get(1),
        ended_at: row.get(2),
        reason: PauseReason::parse(row.get::<&str, _>(3))?,
    })
}

/// Erasure is independent of expiry. Invalidate the entire text-bearing
/// document if any part intersects, preserving only time outside the cut.
pub(crate) async fn erase_interval(
    conn: &mut SqliteConnection,
    settings: &ActivitySettings,
    revision: i64,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<(), StoreError> {
    let (a, b) = (start.timestamp_millis(), end.timestamp_millis());
    super::exchange::batches::erase(conn, a, b).await?;
    query("INSERT INTO activity_removals VALUES(?,?,?)")
        .bind(revision)
        .bind(a)
        .bind(b)
        .execute(&mut *conn)
        .await?;
    let sessions=query("SELECT id,started_at,ended_at,app_name,bundle_id,context FROM timeline_sessions WHERE started_at<? AND ended_at>?")
        .bind(timestamp(end)).bind(timestamp(start)).fetch_all(&mut *conn).await?;
    let policy = settings.evidence_policy();
    let mut spans = vec![];
    for row in sessions {
        let id = row.get::<i64, _>(0);
        if !super::timeline::session_excluded(row.get(3), row.get(4), row.get(5), None, settings)
            && !query("SELECT browser_url FROM timeline_session_windows WHERE session_id=?")
                .bind(id)
                .fetch_all(&mut *conn)
                .await?
                .iter()
                .any(|r| super::filter::url_matches_domains(r.get(0), &settings.ignored_domains))
        {
            if let (Some(lo), Some(hi)) = (parse_time(row.get(1)), parse_time(row.get(2))) {
                spans.push((lo.timestamp_millis(), hi.timestamp_millis(), policy.clone()));
            }
        }
        query("DELETE FROM timeline_search WHERE session_id=?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        query("DELETE FROM timeline_sessions WHERE id=?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    for r in
        query("SELECT start_ms,end_ms,policy FROM retained_spans WHERE start_ms<? AND end_ms>?")
            .bind(b)
            .bind(a)
            .fetch_all(&mut *conn)
            .await?
    {
        spans.push((r.get(0), r.get(1), r.get(2)));
    }
    for statement in [
        "DELETE FROM retained_spans WHERE start_ms<? AND end_ms>?",
        "DELETE FROM project_facts WHERE start_ms<? AND end_ms>?",
        "DELETE FROM parallel_intervals WHERE start_ms<? AND end_ms>?",
        "DELETE FROM activity_intents WHERE start_ms<? AND coalesce(end_ms,9223372036854775807)>?",
        "UPDATE activity_revisions SET edit=NULL WHERE from_ms<? AND to_ms>? AND to_ms<9223372036854775807",
    ] {query(statement).bind(b).bind(a).execute(&mut *conn).await?;}
    for (lo, hi, stamp) in spans {
        for (x, y) in [(lo, a), (b, hi)] {
            if x < y {
                query("INSERT OR IGNORE INTO retained_spans VALUES(?,?,?)")
                    .bind(x)
                    .bind(y)
                    .bind(&stamp)
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    for statement in [
        "DELETE FROM frames WHERE captured_at>=? AND captured_at<?",
        "DELETE FROM secondary_frames WHERE captured_at>=? AND captured_at<?",
        "DELETE FROM input_events WHERE occurred_at>=? AND occurred_at<?",
        "DELETE FROM coding_agent_blocks WHERE ended_at>=? AND started_at<?",
        "DELETE FROM timeline_search WHERE seen_at>=? AND seen_at<?",
    ] {
        query(statement)
            .bind(timestamp(start))
            .bind(timestamp(end))
            .execute(&mut *conn)
            .await?;
    }
    query("DELETE FROM frame_texts WHERE NOT EXISTS(SELECT 1 FROM frames WHERE text_id=frame_texts.id) AND NOT EXISTS(SELECT 1 FROM secondary_frames WHERE text_id=frame_texts.id)").execute(&mut *conn).await?;
    // Keep the processing cursor. A pending builder holding an erased
    // window cannot complete a session on a later pass.
    if let Some(r) = query("SELECT state_json FROM timeline_state WHERE id=1")
        .fetch_optional(&mut *conn)
        .await?
    {
        let state: super::timeline::db::EtlState =
            serde_json::from_str(r.get(0)).unwrap_or_default();
        if state
            .builder
            .last_frame
            .is_some_and(|f| (start..end).contains(&f.at))
            || state
                .builder
                .open
                .is_some_and(|s| s.started_at < end && s.ended_at > start)
        {
            query("DELETE FROM timeline_state")
                .execute(&mut *conn)
                .await?;
        }
    }
    for table in [
        "day_summaries",
        "day_workstreams",
        "day_hour_reports",
        "activity_reviews",
    ] {
        query(&format!("DELETE FROM {table} WHERE day BETWEEN ? AND ?"))
            .bind(start.with_timezone(&chrono::Local).date_naive().to_string())
            .bind(
                (end - chrono::Duration::milliseconds(1))
                    .with_timezone(&chrono::Local)
                    .date_naive()
                    .to_string(),
            )
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::key::{ActivityKeyStore, MemoryKeyStore};
    use crate::day_intelligence::db::workstreams_of_day;
    use crate::day_intelligence::workstreams::WorkstreamDto;
    use chrono::{Duration as ChronoDuration, TimeZone};
    use sqlx::connection::Connection;
    use sqlx::pool::PoolConnection;
    use sqlx::query_as::query_as;
    use sqlx::query_scalar::query_scalar;
    use sqlx::transaction::Transaction;
    use sqlx_sqlite::Sqlite;

    const WORKSTREAM_DAY: &str = "2026-10-01";
    const READ_DEADLINE: Duration = Duration::from_secs(12);

    fn temp_db() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(ACTIVITY_DB_FILE);
        (dir, path)
    }

    fn at(day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, day, hour, 0, 0).unwrap()
    }

    fn frame(at: DateTime<Utc>, text: &str) -> NewFrame {
        NewFrame {
            captured_at: at,
            app_name: "Zed".into(),
            bundle_id: Some("dev.zed.Zed".into()),
            window_title: Some("main.rs".into()),
            browser_url: None,
            text_source: TextSource::Accessibility,
            text: Some(text.into()),
            input_idle_ms: None,
        }
    }

    async fn workstream_fixture() -> (tempfile::TempDir, ActivityStore, PoolConnection<Sqlite>) {
        let (dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        // Migration returns its lease asynchronously. Wait for that connection
        // so seeding the fixture cannot accidentally open an extra one.
        let mut writer = tokio::time::timeout(READ_DEADLINE, async {
            loop {
                if let Some(connection) = store.pool().try_acquire() {
                    break connection;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the migration connection must return");
        query(
            "INSERT INTO day_workstreams (id, day, title, summary, first_hour, last_hour, created_at, updated_at)
             VALUES (1, ?, 'Committed title', 'Summary', '2026-10-01T09', '2026-10-01T09', 'x', 'x')",
        )
        .bind(WORKSTREAM_DAY)
        .execute(&mut *writer)
        .await
        .unwrap();
        query(
            "INSERT INTO day_workstream_hours (workstream_id, hour, minutes, note)
             VALUES (1, '2026-10-01T09', 35, 'Committed note')",
        )
        .execute(&mut *writer)
        .await
        .unwrap();
        (dir, store, writer)
    }

    async fn read_workstreams_under_writer(
        store: &ActivityStore,
        scenario: &str,
    ) -> Result<Vec<WorkstreamDto>, StoreError> {
        let pool = store.pool();
        let start = std::time::Instant::now();
        eprintln!(
            "{scenario}: size={}, idle={}, max={}",
            pool.size(),
            pool.num_idle(),
            pool.options().get_max_connections()
        );
        let read = tokio::time::timeout(READ_DEADLINE, workstreams_of_day(store, WORKSTREAM_DAY))
            .await
            .expect("read deadline must leave time to surface SQLite's busy error");
        eprintln!("{scenario}: read returned after {:?}", start.elapsed());
        read
    }

    async fn hold_workstream_writer(writer: &mut SqliteConnection) -> Transaction<'_, Sqlite> {
        let mut tx = writer.begin_with("BEGIN IMMEDIATE").await.unwrap();
        query("UPDATE day_workstreams SET title = 'Uncommitted title' WHERE id = 1")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx
    }

    fn assert_committed_workstream(workstreams: &[WorkstreamDto]) {
        assert_eq!(workstreams.len(), 1);
        let workstream = &workstreams[0];
        assert_eq!(workstream.id, 1);
        assert_eq!(workstream.title, "Committed title");
        assert_eq!(workstream.hours.len(), 1);
        assert_eq!(workstream.hours[0].note, "Committed note");
        assert_eq!(workstream.seconds, 35 * 60);
    }

    #[tokio::test]
    async fn workstreams_open_a_new_reader_while_a_writer_is_active() {
        let (_dir, store, mut writer) = workstream_fixture().await;
        let pool = store.pool();
        let tx = hold_workstream_writer(&mut writer).await;

        assert_eq!(pool.size(), 1);
        assert_eq!(pool.num_idle(), 0);
        let read = read_workstreams_under_writer(&store, "new reader").await;
        tx.rollback().await.unwrap();
        writer.return_to_pool().await;
        store.close().await;

        assert_committed_workstream(&read.expect("new reader must see the committed snapshot"));
    }

    #[tokio::test]
    async fn workstreams_replace_a_closed_reader_while_a_writer_is_active() {
        let (_dir, store, mut writer) = workstream_fixture().await;
        let pool = store.pool();
        // Lease the other slots so the warmed read must use this reader, and
        // closing it leaves exactly one slot for a replacement.
        let mut reader = pool.acquire().await.unwrap();
        let mut held = Vec::new();
        for _ in 2..MAX_CONNECTIONS {
            held.push(pool.acquire().await.unwrap());
        }
        let tx = hold_workstream_writer(&mut writer).await;
        reader.return_to_pool().await;
        assert_eq!(pool.size(), MAX_CONNECTIONS);
        assert_eq!(pool.num_idle(), 1);
        let warm = read_workstreams_under_writer(&store, "warmed reader")
            .await
            .expect("warmed reader must see the committed snapshot");
        assert_committed_workstream(&warm);

        pool.acquire().await.unwrap().close().await.unwrap();
        assert_eq!(pool.size(), MAX_CONNECTIONS - 1);
        assert_eq!(pool.num_idle(), 0);
        let read = read_workstreams_under_writer(&store, "replacement reader").await;
        tx.rollback().await.unwrap();
        for mut connection in held {
            connection.return_to_pool().await;
        }
        writer.return_to_pool().await;
        store.close().await;

        assert_eq!(
            read.expect("replacement reader must see the committed snapshot"),
            warm
        );
    }

    async fn assert_activity_connection(connection: &mut SqliteConnection) {
        let cipher: String = query_scalar("PRAGMA cipher_version")
            .fetch_one(&mut *connection)
            .await
            .unwrap();
        assert!(!cipher.trim().is_empty());
        let journal_mode: String = query_scalar("PRAGMA journal_mode")
            .fetch_one(&mut *connection)
            .await
            .unwrap();
        assert_eq!(journal_mode, "wal");
        eprintln!("SQLCipher {cipher}, journal_mode={journal_mode}");
        for (pragma, expected) in [
            ("PRAGMA auto_vacuum", 2),
            ("PRAGMA foreign_keys", 1),
            ("PRAGMA busy_timeout", 5_000),
            ("PRAGMA cache_size", -16_384),
        ] {
            let value: i64 = query_scalar(pragma)
                .fetch_one(&mut *connection)
                .await
                .unwrap();
            assert_eq!(value, expected, "{pragma}");
            eprintln!("{pragma} = {value}");
        }
    }

    #[tokio::test]
    async fn fresh_and_reopened_activity_databases_keep_incremental_vacuum_and_history() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store
            .insert_frame(&frame(at(1, 10), "persisted"))
            .await
            .unwrap();
        let mut first = store.pool().acquire().await.unwrap();
        let mut second = store.pool().acquire().await.unwrap();
        assert_activity_connection(&mut first).await;
        assert_activity_connection(&mut second).await;
        let history_sql =
            "SELECT version, name, applied_at FROM schema_migrations ORDER BY version";
        let history: Vec<(i64, String, String)> =
            query_as(history_sql).fetch_all(&mut *first).await.unwrap();
        assert_eq!(history.len(), MIGRATIONS.len());
        first.return_to_pool().await;
        second.return_to_pool().await;
        store.close().await;

        let reopened = ActivityStore::open(&path, &keys).await.unwrap();
        let mut first = reopened.pool().acquire().await.unwrap();
        let mut second = reopened.pool().acquire().await.unwrap();
        assert_activity_connection(&mut first).await;
        assert_activity_connection(&mut second).await;
        let reopened_history: Vec<(i64, String, String)> =
            query_as(history_sql).fetch_all(&mut *first).await.unwrap();
        assert_eq!(reopened_history, history);
        first.return_to_pool().await;
        second.return_to_pool().await;
        let frames = reopened.frames_after(0, 10).await.unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].text.as_deref(), Some("persisted"));
        reopened.close().await;
    }

    #[tokio::test]
    async fn incompatible_activity_migration_history_refuses_to_open() {
        for (statement, newer) in [
            (
                "UPDATE schema_migrations SET name = 'different' WHERE version = 1",
                false,
            ),
            (
                "INSERT INTO schema_migrations VALUES (9999, 'future', 'x')",
                true,
            ),
        ] {
            let (_dir, path) = temp_db();
            let keys = MemoryKeyStore::default();
            let store = ActivityStore::open(&path, &keys).await.unwrap();
            query(statement).execute(store.pool()).await.unwrap();
            store.close().await;

            let error = ActivityStore::open(&path, &keys)
                .await
                .err()
                .expect("incompatible migration history must fail");
            match (newer, error) {
                (false, StoreError::SchemaMismatch(_)) | (true, StoreError::NewerSchema(9999)) => {}
                (_, other) => panic!("unexpected migration error: {other}"),
            }
        }
    }

    #[tokio::test]
    async fn activity_stage8_legacy_file_rolls_back_and_resumes_only_pending_frames() {
        use crate::activity::{settings, timeline};
        use crate::day_intelligence::{db::hour_reports_of_day, hour::TimeOrigin};

        let (dir, path) = temp_db();
        let config = settings::settings_path(dir.path());
        let saved=br#"{"defaultsVersion":1,"enabled":false,"mcpServer":false,"retentionDays":14,"ignoredApps":["Blocked"],"futureField":"unchanged"}"#;
        std::fs::write(&config, saved).unwrap();
        let keys = MemoryKeyStore::default();
        let key = generate_key_hex();
        keys.store(&key).unwrap();
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .pragma("key", format!("\"x'{}'\"", key.as_str()))
            .journal_mode(SqliteJournalMode::Wal)
            .auto_vacuum(SqliteAutoVacuum::Incremental);
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        query("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY,name TEXT NOT NULL,applied_at TEXT NOT NULL)").execute(&db).await.unwrap();
        for m in &MIGRATIONS[..6] {
            for sql in m.statements {
                query(sql).execute(&db).await.unwrap();
            }
            query("INSERT INTO schema_migrations VALUES(?,?,'legacy')")
                .bind(m.version)
                .bind(m.name)
                .execute(&db)
                .await
                .unwrap();
        }
        query(r#"INSERT INTO day_hour_reports(hour,day,started_at,ended_at,active_minutes,summary,activities_json,distilled,distill_json,locale,provider,generated_at)
            VALUES('2026-09-29T09','2026-09-29','2026-09-29T09:00:00Z','2026-09-29T10:00:00Z',12,'Old report','[{"description":"Legacy","minutes":12}]','','{}','en','fixture','2026-09-29T10:01:00Z')"#).execute(&db).await.unwrap();
        let old = at(1, 9);
        let fresh = at(29, 10);
        let legacy = ActivityStore { pool: db };
        legacy
            .insert_frame(&frame(old, "ExpiredMarker"))
            .await
            .unwrap();
        legacy
            .advance_processing_cursor(TIMELINE_CONSUMER, 1, old)
            .await
            .unwrap();
        for seconds in [0, 2] {
            legacy
                .insert_frame(&frame(fresh + ChronoDuration::seconds(seconds), "Pending"))
                .await
                .unwrap();
        }
        // Abort the last stamp after all six pending DDL groups have run.
        query("CREATE TRIGGER fault BEFORE INSERT ON schema_migrations WHEN NEW.version=12 BEGIN SELECT RAISE(ABORT,'stage8 interrupted'); END")
            .execute(legacy.pool()).await.unwrap();
        legacy.close().await;
        assert!(
            matches!(ActivityStore::open(&path,&keys).await,Err(StoreError::Sql(e)) if e.to_string().contains("stage8 interrupted"))
        );
        let raw = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        let count = |sql: &'static str| query_scalar::<_, i64>(sql);
        assert_eq!(
            count("SELECT count(*) FROM schema_migrations")
                .fetch_one(&raw)
                .await
                .unwrap(),
            6
        );
        assert_eq!(count("SELECT count(*) FROM sqlite_master WHERE name IN ('capture_intervals','parallel_intervals','activity_identity','trace_batches')").fetch_one(&raw).await.unwrap(),0);
        assert_eq!(
            count("SELECT last_frame_id FROM processing_cursor WHERE consumer='timeline'")
                .fetch_one(&raw)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM frames")
                .fetch_one(&raw)
                .await
                .unwrap(),
            3
        );
        query("DROP TRIGGER fault").execute(&raw).await.unwrap();
        raw.close().await;
        let mut prior = None;
        for pass in 0..2 {
            let settings = settings::load_at_startup(&config);
            assert!(!settings.enabled && !settings.mcp_server && !settings.allow_continuity);
            assert_eq!(settings.retention_days, 14);
            assert_eq!(settings.ignored_apps, ["Blocked"]);
            assert_eq!(std::fs::read(&config).unwrap(), saved);
            let store = ActivityStore::open(&path, &keys).await.unwrap();
            let stamps: Vec<(i64, String, String)> =
                query_as("SELECT version,name,applied_at FROM schema_migrations ORDER BY version")
                    .fetch_all(store.pool())
                    .await
                    .unwrap();
            assert_eq!(stamps.len(), MIGRATIONS.len());
            assert!(stamps[..6].iter().all(|s| s.2 == "legacy"));
            if let Some(prev) = prior.replace(stamps.clone()) {
                assert_eq!(prev, stamps);
            }
            let reports = hour_reports_of_day(&store, "2026-09-29").await.unwrap();
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].activities[0].origin, TimeOrigin::Legacy);
            assert_eq!(reports[0].activities[0].minutes, 12);
            assert!(reports[0].activities[0].seconds.is_none());
            let now = at(30, 12);
            let result = timeline::etl::run_pass(&store, now, &[]).await.unwrap();
            assert_eq!(result.frames, if pass == 0 { 2 } else { 0 });
            assert_eq!(
                store
                    .processing_cursor(TIMELINE_CONSUMER)
                    .await
                    .unwrap()
                    .last_frame_id,
                3
            );
            let view = timeline::timeline_view(&store, &settings, old, now, now)
                .await
                .unwrap();
            assert_eq!(view.sessions.len(), 1);
            assert_eq!(view.sessions[0].started_at, timestamp(fresh));
            assert_eq!(
                count("SELECT count(*) FROM timeline_search WHERE body LIKE '%ExpiredMarker%'")
                    .fetch_one(store.pool())
                    .await
                    .unwrap(),
                0
            );
            store.close().await;
        }
    }

    #[tokio::test]
    async fn migration_6_adds_nullable_idle_time_and_preserves_old_frames() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store.insert_frame(&frame(at(1, 10), "kept")).await.unwrap();
        // Reconstruct the released v5 shape without rewriting catalog entries.
        let columns = query("PRAGMA table_info(frames)")
            .fetch_all(store.pool())
            .await
            .unwrap();
        if columns
            .iter()
            .any(|row| row.get::<&str, _>("name") == "input_idle_ms")
        {
            query("ALTER TABLE frames DROP COLUMN input_idle_ms")
                .execute(store.pool())
                .await
                .unwrap();
        }
        query("DELETE FROM schema_migrations WHERE version >= 6")
            .execute(store.pool())
            .await
            .unwrap();
        store.close().await;
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let idle: Option<i64> = query("SELECT input_idle_ms FROM frames")
            .fetch_one(store.pool())
            .await
            .expect("migration 6 adds the idle column")
            .get(0);
        assert_eq!(idle, None, "old frames have no invented presence signal");
        let versions: Vec<i64> = query("SELECT version FROM schema_migrations ORDER BY version")
            .fetch_all(store.pool())
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(versions, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(
            store.frames_after(0, 10).await.unwrap()[0].text.as_deref(),
            Some("kept")
        );
    }

    #[tokio::test]
    async fn missing_key_with_existing_file_refuses_to_open_and_keeps_the_file() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        ActivityStore::open(&path, &keys)
            .await
            .unwrap()
            .close()
            .await;
        keys.delete().unwrap();

        let error = ActivityStore::open(&path, &keys)
            .await
            .err()
            .expect("must fail");
        assert!(matches!(error, StoreError::KeyMissing));
        assert!(path.exists(), "nothing may be deleted automatically");
        assert!(
            keys.current().is_none(),
            "no new key may be minted over old data"
        );
    }

    #[tokio::test]
    async fn recreate_replaces_the_unreadable_database_with_a_fresh_key() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store.insert_frame(&frame(at(1, 10), "old")).await.unwrap();
        store.close().await;
        keys.delete().unwrap();

        let store = ActivityStore::recreate(&path, &keys)
            .await
            .expect("recreate");
        assert!(keys.current().is_some());
        assert!(store.frames_after(0, 10).await.unwrap().is_empty());
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn windows_recreate_waits_for_a_connection_returning_during_close() {
        use std::future::{poll_fn, Future};
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        use std::task::Poll;
        use tokio::sync::Notify;

        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let key = generate_key_hex();
        keys.store(&key).unwrap();
        let armed = Arc::new(AtomicBool::new(false));
        let returning = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .pragma("key", format!("\"x'{}'\"", key.as_str()));
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .after_release({
                let armed = armed.clone();
                let returning = returning.clone();
                let resume = resume.clone();
                move |_, _| {
                    let armed = armed.clone();
                    let returning = returning.clone();
                    let resume = resume.clone();
                    Box::pin(async move {
                        if armed.swap(false, Ordering::AcqRel) {
                            returning.notify_one();
                            resume.notified().await;
                        }
                        Ok(true)
                    })
                }
            })
            .connect_with(options)
            .await
            .unwrap();
        migrate(&pool).await.unwrap();
        let store = ActivityStore { pool };
        store.insert_frame(&frame(at(1, 10), "old")).await.unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        let mut idle = store.pool.acquire().await.unwrap();
        idle.return_to_pool().await;
        drop(idle);
        armed.store(true, Ordering::Release);
        let return_task = tokio::spawn(connection.return_to_pool());
        drop(connection);
        tokio::time::timeout(Duration::from_secs(5), returning.notified())
            .await
            .expect("connection must enter its asynchronous return");
        // Drain the idle connection while another is paused in its return.
        // SQLx 0.8 can finish its close future before that return completes.
        {
            let draining = store.pool.close();
            tokio::pin!(draining);
            tokio::time::timeout(
                Duration::from_secs(5),
                poll_fn(|cx| {
                    let _ = draining.as_mut().poll(cx);
                    if store.pool.size() == 1 {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                }),
            )
            .await
            .expect("idle connection must finish closing");
        }
        let closing = store.close();
        tokio::pin!(closing);
        let closed_early = poll_fn(|cx| Poll::Ready(closing.as_mut().poll(cx).is_ready())).await;
        resume.notify_one();
        if !closed_early {
            tokio::time::timeout(Duration::from_secs(5), closing)
                .await
                .expect("close must finish after its returning connection");
        }
        return_task.await.unwrap();
        // Clean up even on RED, without retrying recreation.
        store.pool.close().await;
        assert!(
            !closed_early,
            "close returned while a SQLite connection was still returning"
        );
        keys.delete().unwrap();

        let recreated = ActivityStore::recreate(&path, &keys).await;
        let recreated = recreated.expect("closed database must be replaceable on Windows");
        assert!(recreated.frames_after(0, 10).await.unwrap().is_empty());
        recreated.close().await;
    }

    #[tokio::test]
    async fn timeline_database_upgrades_with_coding_agents_table_as_migration_3() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        // A database written by the timeline build: migrations 1 and 2 only.
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store.insert_frame(&frame(at(1, 10), "kept")).await.unwrap();
        for statement in [
            "DROP TABLE coding_agent_blocks",
            "DROP TABLE day_workstream_hours",
            "DROP TABLE day_workstreams",
            "DROP TABLE day_hour_reports",
            "DROP TABLE day_summaries",
            "DROP TABLE activity_reviews",
            "DROP TABLE activity_goals",
            "DROP TABLE day_intelligence_runs",
            "ALTER TABLE frames DROP COLUMN input_idle_ms",
            "DELETE FROM schema_migrations WHERE version >= 3",
        ] {
            query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let store = ActivityStore::open(&path, &keys).await.expect("upgrade");
        let history: Vec<(i64, String)> =
            query("SELECT version, name FROM schema_migrations ORDER BY version")
                .fetch_all(&store.pool)
                .await
                .unwrap()
                .iter()
                .map(|row| (row.get(0), row.get(1)))
                .collect();
        assert_eq!(
            history,
            vec![
                (1, "activity_capture".to_string()),
                (2, "activity_timeline".to_string()),
                (3, "coding_agent_blocks".to_string()),
                (4, "day_intelligence".to_string()),
                (5, "day_workstream_periods".to_string()),
                (6, "frame_input_idle".to_string()),
                (7, "capture_health".to_string()),
                (8, "parallel_presence".to_string()),
                (9, "activity_objectives".to_string()),
                (10, "day_activity_reviews".to_string()),
                (11, "retained_activity".to_string()),
                (12, "trace_exchange".to_string()),
            ]
        );
        assert!(store
            .coding_agent_blocks_between(at(1, 0), at(2, 0))
            .await
            .unwrap()
            .is_empty());
        assert_eq!(store.frames_after(0, 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn coding_agents_database_upgrades_with_day_intelligence_as_migration_4() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        // A database written by the coding-agents build: migrations 1 to 3.
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store.insert_frame(&frame(at(1, 10), "kept")).await.unwrap();
        for statement in [
            "DROP TABLE day_workstream_hours",
            "DROP TABLE day_workstreams",
            "DROP TABLE day_hour_reports",
            "DROP TABLE day_summaries",
            "DROP TABLE activity_reviews",
            "DROP TABLE activity_goals",
            "DROP TABLE day_intelligence_runs",
            "ALTER TABLE frames DROP COLUMN input_idle_ms",
            "DELETE FROM schema_migrations WHERE version >= 4",
        ] {
            query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let store = ActivityStore::open(&path, &keys).await.expect("upgrade");
        let versions: Vec<i64> = query("SELECT version FROM schema_migrations ORDER BY version")
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(versions, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert!(
            crate::day_intelligence::db::summary_of_day(&store, "2026-10-01")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(store.frames_after(0, 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn day_intelligence_database_keeps_its_workstreams_known_by_hour_after_migration_5() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        // A database written by the day-intelligence build: migrations 1 to 4,
        // with a workstream hour that has only its minutes.
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        for statement in [
            "ALTER TABLE day_workstream_hours DROP COLUMN periods_json",
            "ALTER TABLE frames DROP COLUMN input_idle_ms",
            "DELETE FROM schema_migrations WHERE version >= 5",
            "INSERT INTO day_workstreams (id, day, title, summary, first_hour, last_hour, created_at, updated_at)
             VALUES (1, '2026-10-01', 'Login fix', 's', '2026-10-01T09', '2026-10-01T09', 'x', 'x')",
            "INSERT INTO day_workstream_hours (workstream_id, hour, minutes, note)
             VALUES (1, '2026-10-01T09', 35, 'Fixed the redirect')",
        ] {
            query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let store = ActivityStore::open(&path, &keys).await.expect("upgrade");
        let workstreams = crate::day_intelligence::db::workstreams_of_day(&store, "2026-10-01")
            .await
            .unwrap();
        assert_eq!(workstreams.len(), 1);
        assert_eq!(workstreams[0].minutes, 35);
        assert_eq!(workstreams[0].hours[0].periods, None);
        assert_eq!(workstreams[0].hours[0].located_minutes, 0);
    }

    #[tokio::test]
    async fn wrong_key_is_reported_not_overwritten() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        ActivityStore::open(&path, &keys)
            .await
            .unwrap()
            .close()
            .await;
        keys.store(&crate::activity::key::generate_key_hex())
            .unwrap();

        let error = ActivityStore::open(&path, &keys)
            .await
            .err()
            .expect("must fail");
        assert!(matches!(error, StoreError::KeyRejected));
    }

    #[tokio::test]
    async fn identical_text_is_stored_once() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store.insert_frame(&frame(at(1, 10), "same")).await.unwrap();
        store.insert_frame(&frame(at(1, 11), "same")).await.unwrap();
        let frames = store.frames_after(0, 10).await.unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].text.as_deref(), Some("same"));
        assert_eq!(frames[0].text_id, frames[1].text_id);
    }

    #[tokio::test]
    async fn retention_keeps_old_frames_the_timeline_has_not_processed() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let old_a = store.insert_frame(&frame(at(1, 9), "a")).await.unwrap();
        let old_b = store.insert_frame(&frame(at(1, 10), "b")).await.unwrap();
        let recent = store.insert_frame(&frame(at(30, 10), "c")).await.unwrap();
        let now = at(30, 12);

        // Cursor at zero: nothing processed, nothing deleted even past 30 days.
        let report = store.prune(now, 7).await.unwrap();
        assert_eq!(report.frames, 0);
        assert_eq!(store.frames_after(0, 10).await.unwrap().len(), 3);

        // The timeline processed only the first old frame.
        store
            .advance_processing_cursor(TIMELINE_CONSUMER, old_a, at(1, 9))
            .await
            .unwrap();
        let report = store.prune(now, 7).await.unwrap();
        assert_eq!(report.frames, 1);
        let ids: Vec<i64> = store
            .frames_after(0, 10)
            .await
            .unwrap()
            .into_iter()
            .map(|frame| frame.id)
            .collect();
        assert_eq!(ids, vec![old_b, recent]);
        // The orphaned text row went with it; shared text is kept.
        assert_eq!(store.text_row_count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn processing_cursor_only_moves_forward() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let initial = store.processing_cursor(TIMELINE_CONSUMER).await.unwrap();
        assert_eq!(initial.last_frame_id, 0);
        store
            .advance_processing_cursor(TIMELINE_CONSUMER, 5, at(2, 10))
            .await
            .unwrap();
        let after = store
            .advance_processing_cursor(TIMELINE_CONSUMER, 3, at(2, 9))
            .await
            .unwrap();
        assert_eq!(after.last_frame_id, 5);
    }

    #[tokio::test]
    async fn pauses_open_and_close_with_reason() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let id = store
            .open_pause(PauseReason::Manual, at(3, 10))
            .await
            .unwrap();
        store
            .close_pause(id, at(3, 10) + ChronoDuration::minutes(5))
            .await
            .unwrap();
        let pauses = store.pauses_between(at(3, 0), at(4, 0)).await.unwrap();
        assert_eq!(pauses.len(), 1);
        assert_eq!(pauses[0].reason, PauseReason::Manual);
        assert!(pauses[0].ended_at.is_some());
    }

    #[tokio::test]
    async fn retention_stage5_recovers_from_interrupted_cleanup_with_pending_frames() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let now = at(30, 12);
        let old = at(1, 9);
        store
            .insert_frame(&frame(old, "SensitiveRow"))
            .await
            .unwrap();
        query("WITH RECURSIVE indices(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM indices WHERE i<1030)
              INSERT INTO frames(captured_at,app_name,text_source,text_id)
              SELECT f.captured_at,f.app_name,f.text_source,f.text_id FROM frames f,indices WHERE f.id=1").execute(store.pool()).await.unwrap();
        store
            .advance_processing_cursor(TIMELINE_CONSUMER, 1030, old)
            .await
            .unwrap();
        let report = store.prune(now, 7).await.unwrap();
        assert_eq!(report.frames, 1024);
        store.close().await;
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let settings = ActivitySettings {
            retention_days: 7,
            ..Default::default()
        };
        store.sweep(now, &settings).await.unwrap();
        let left = store.frames_after(0, 100).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, 1031);
        assert_eq!(
            store
                .processing_cursor(TIMELINE_CONSUMER)
                .await
                .unwrap()
                .last_frame_id,
            1030
        );
        assert_eq!(
            store
                .debug_export(path.parent().unwrap(), now, 500, &settings, || true)
                .await
                .unwrap()
                .frames,
            0
        );
    }

    #[tokio::test]
    async fn debug_export_contains_rows_but_never_the_key() {
        let (dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        store
            .insert_frame(&frame(at(5, 10), "exported text"))
            .await
            .unwrap();
        store
            .insert_input_events(&[NewInputEvent {
                occurred_at: at(5, 10),
                kind: InputEventKind::Clipboard,
                app_name: Some("Zed".into()),
                count: 1,
                clipboard_text: Some("[redacted]".into()),
            }])
            .await
            .unwrap();
        let export = store
            .debug_export(
                dir.path(),
                at(5, 11),
                500,
                &ActivitySettings::default(),
                || true,
            )
            .await
            .expect("export");
        assert_eq!(export.frames, 1);
        assert_eq!(export.input_events, 1);
        let body = std::fs::read_to_string(&export.path).unwrap();
        assert!(body.contains("exported text"));
        let old = store
            .debug_export(
                dir.path(),
                at(5, 11) + chrono::Duration::days(31),
                500,
                &ActivitySettings::default(),
                || true,
            )
            .await
            .unwrap();
        assert_eq!(old.frames, 0);
        assert!(!std::fs::read_to_string(old.path)
            .unwrap()
            .contains("exported text"));
        let key = keys.current().unwrap();
        assert!(!body.contains(&key));
        assert!(!body.to_lowercase().contains(&key.to_lowercase()));
    }

    #[tokio::test]
    async fn non_clipboard_events_cannot_carry_text() {
        let (_dir, path) = temp_db();
        let keys = MemoryKeyStore::default();
        let store = ActivityStore::open(&path, &keys).await.unwrap();
        let result = store
            .insert_input_events(&[NewInputEvent {
                occurred_at: at(5, 10),
                kind: InputEventKind::Key,
                app_name: Some("Zed".into()),
                count: 1,
                clipboard_text: Some("typed".into()),
            }])
            .await;
        assert!(result.is_err(), "schema must reject content on key events");
    }
}
