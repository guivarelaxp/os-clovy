//! MCP calls against test databases: the protocol handler directly, and the
//! real relay (`stdio::relay`) through the authenticated socket.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use serde_json::{json, Value};
use sqlx::query::query;
use sqlx_sqlite::SqlitePool;

use super::tools::{ActivityAccess, McpData};
use super::*;
use crate::activity::key::MemoryKeyStore;
use crate::activity::settings::ActivitySettings;
use crate::activity::store::{ActivityStore, NewFrame, TextSource, ACTIVITY_DB_FILE};
use crate::activity::timeline::etl::run_pass;
use crate::db::repositories::Repositories;

pub(super) fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 1, hour, minute, 0).unwrap()
}

/// Notes, dictations, and memories in the default profile, and a decoy of
/// each in another profile.
pub(crate) async fn notes_pool() -> SqlitePool {
    let pool = sqlx_sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    crate::db::migrations::run_migrations(&pool).await.unwrap();
    // Transcripts reference audio artifacts the fixture does not need.
    query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .unwrap();
    let repositories = Repositories::new(pool.clone());
    for (id, profile, title, content, transcript) in [
        (
            "note-roadmap",
            "default",
            "Roadmap sync",
            "Decisions: ship the zephyr importer on Friday after QA signs off.",
            "Alice: the zephyr importer is blocked by QA until Thursday.",
        ),
        (
            "note-other-profile",
            "work",
            "Zephyr budget",
            "Other profile: zephyr budget is confidential.",
            "",
        ),
        (
            "note-unrelated",
            "default",
            "Lunch",
            "Pizza on Tuesday.",
            "",
        ),
    ] {
        repositories
            .create_note_with_id(profile, None, id)
            .await
            .unwrap();
        query("UPDATE notes SET title = ?, edited_content = ? WHERE id = ?")
            .bind(title)
            .bind(content)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        if !transcript.is_empty() {
            query("INSERT INTO transcripts (id, note_id, audio_artifact_id, text, provider, status, created_at, updated_at) VALUES (?, ?, 'audio', ?, 'test', 'completed', ?, ?)")
                .bind(format!("transcript-{id}"))
                .bind(id)
                .bind(transcript)
                .bind(Utc::now().to_rfc3339())
                .bind(Utc::now().to_rfc3339())
                .execute(&pool)
                .await
                .unwrap();
        }
    }
    for (id, profile, text) in [
        (
            "dictation-1",
            "default",
            "Remember to call Bruno about zephyr.",
        ),
        ("dictation-2", "default", "Buy coffee."),
        ("dictation-3", "work", "Zephyr work dictation."),
    ] {
        query("INSERT INTO dictation_history (id, text, language, provider, created_at, profile) VALUES (?, ?, 'en', 'test', ?, ?)")
            .bind(id)
            .bind(text)
            .bind(Utc::now().to_rfc3339())
            .bind(profile)
            .execute(&pool)
            .await
            .unwrap();
    }
    repositories
        .create_memory("default", None, "Prefers short summaries.", "user")
        .await
        .unwrap();
    repositories
        .create_memory("work", None, "Work profile memory.", "user")
        .await
        .unwrap();
    pool
}

/// The morning of `at(9, 0)`: Code, Firefox on docs.rs, 1Password.
pub(super) async fn activity_store() -> (tempfile::TempDir, ActivityStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ActivityStore::open(
        &dir.path().join(ACTIVITY_DB_FILE),
        &MemoryKeyStore::default(),
    )
    .await
    .unwrap();
    let runs = [
        (
            at(9, 0),
            150,
            "Code",
            "etl.rs - os-clovy",
            None,
            "fn run_pass",
        ),
        (
            at(9, 5),
            60,
            "Firefox",
            "Rust FTS",
            Some("https://docs.rs/zephyrine"),
            "zephyrine crate docs",
        ),
        (at(9, 7), 30, "1Password", "Vault", None, "secret"),
    ];
    for (start, count, app, title, url, text) in runs {
        for index in 0..count {
            store
                .insert_frame(&NewFrame {
                    captured_at: start + Duration::seconds(index * 2),
                    app_name: app.into(),
                    bundle_id: None,
                    window_title: Some(title.into()),
                    browser_url: url.map(str::to_string),
                    text_source: TextSource::Accessibility,
                    text: Some(format!("{text} {index}")),
                    input_idle_ms: None,
                })
                .await
                .unwrap();
        }
    }
    run_pass(&store, at(9, 8), &[]).await.unwrap();
    (dir, store)
}

pub(crate) fn data(notes: SqlitePool, activity: ActivityAccess) -> McpData {
    McpData {
        notes,
        profile: "default".into(),
        memory_enabled: true,
        activity,
        now: at(9, 8),
    }
}

fn capture_on() -> ActivitySettings {
    ActivitySettings {
        enabled: true,
        ..ActivitySettings::default()
    }
}

async fn request(data: &McpData, method: &str, params: Value) -> Value {
    protocol::handle(data, &rpc_request(method, params))
        .await
        .expect("a request is answered")
}

/// A `tools/call` result's JSON payload, or the error text.
async fn call(data: &McpData, name: &str, arguments: Value) -> Result<Value, String> {
    let response = request(
        data,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    if let Some(error) = response.get("error") {
        return Err(error.to_string());
    }
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    if result["isError"] == json!(true) {
        Err(text.to_string())
    } else {
        Ok(serde_json::from_str(text).expect("tool text is JSON"))
    }
}

fn tool_names(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect()
}

const RETIRED_MEDIA_TOOLS: [&str; 3] = ["generate_image", "edit_image", "generate_video"];

fn rpc_request(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

fn assert_retired_media_unavailable(response: Value, name: &str) {
    assert_eq!(response["id"], 7);
    assert_eq!(response["error"]["code"], protocol::INVALID_PARAMS);
    assert_eq!(
        response["error"]["message"],
        format!("Unknown tool: {name}")
    );
    assert!(response.get("result").is_none());
}

#[tokio::test]
async fn bound_mcp_catalog_and_dispatch_exclude_retired_media() {
    let broker = crate::approval_broker::testing::TestBroker::new([]).await;
    let binding = broker.turn(crate::llm::cli::CliKind::Codex, true).await;
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("old-result.mp4");
    let contents = b"synthetic historical artifact";
    std::fs::write(&path, contents).unwrap();
    query("INSERT INTO agent_artifacts (id, session_id, run_id, provenance, action, path, display_name, mime_type, available, created_at) VALUES ('old-video', ?, ?, 'tool', 'created', ?, 'Old result', 'video/mp4', 1, '2026-01-01')")
        .bind(&binding.session_id)
        .bind(&binding.run_id)
        .bind(path.to_str().unwrap())
        .execute(broker.pool())
        .await
        .unwrap();
    let data = data(broker.pool().clone(), ActivityAccess::Off);
    let ctx = tools::ToolCtx {
        data: &data,
        app: None,
        binding: Some(&binding),
        broker: Some(broker.broker()),
    };
    let listing = protocol::handle_in(&ctx, &rpc_request("tools/list", json!({})))
        .await
        .unwrap();
    let listed = tool_names(&listing);
    assert!(listed.iter().any(|name| name == "search_notes"));
    assert!(listed
        .iter()
        .any(|name| name == "list_conversation_artifacts"));
    for name in RETIRED_MEDIA_TOOLS {
        assert!(
            !listed.iter().any(|listed_name| listed_name == name),
            "{name}"
        );
        // The invalid argument type cannot trigger a provider request if a
        // regression ever brings back dispatch independently of discovery.
        let request = rpc_request(
            "tools/call",
            json!({"name": name, "arguments": {"prompt": false, "instruction": false}}),
        );
        let answer = protocol::handle_in(&ctx, &request).await.unwrap();
        assert_retired_media_unavailable(answer, name);
    }
    let history = protocol::handle_in(
        &ctx,
        &rpc_request(
            "tools/call",
            json!({"name": "list_conversation_artifacts", "arguments": {"conversationId": binding.session_id}}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(history["result"]["isError"], false, "{history}");
    let payload: Value =
        serde_json::from_str(history["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let artifacts = payload["items"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["id"], "old-video");
    assert_eq!(artifacts[0]["mimeType"], "video/mp4");
    assert_eq!(artifacts[0]["available"], true);
    assert_eq!(std::fs::read(path).unwrap(), contents);
    assert!(broker.requests().is_empty());
}

#[tokio::test]
async fn external_mcp_catalog_and_dispatch_exclude_retired_media() {
    use crate::approval_broker::external::ExternalApprovalBroker;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let data = data(notes_pool().await, ActivityAccess::Off);
    let ctx = tools::ToolCtx::unbound(&data);
    let root = tempfile::tempdir().unwrap();
    let (peer, _closed, _cancelled) = channel::ExternalConnection::test_connection();
    let notifications = Arc::new(AtomicUsize::new(0));
    let notified = notifications.clone();
    let broker = ExternalApprovalBroker::new(
        || Some("default".to_owned()),
        move || {
            notified.fetch_add(1, Ordering::Relaxed);
        },
        StdDuration::from_secs(5),
    );
    let listing = protocol::handle_external(
        &ctx,
        &peer,
        &broker,
        None,
        Some(root.path()),
        &rpc_request("tools/list", json!({})),
    )
    .await
    .unwrap();
    let listed = tool_names(&listing);
    // This is the external catalog, which includes protected note writes
    // even without an app handle, rather than the public read-only fallback.
    assert!(listed.iter().any(|name| name == "create_note"));
    assert!(listed.iter().any(|name| name == "list_routines"));
    for (name, arguments) in [
        ("generate_image", json!({"prompt": "Synthetic image"})),
        (
            "edit_image",
            json!({"sourcePath": "old.png", "instruction": "Synthetic edit"}),
        ),
        ("generate_video", json!({"jobId": "old-job"})),
    ] {
        assert!(
            !listed.iter().any(|listed_name| listed_name == name),
            "{name}"
        );
        let request = rpc_request("tools/call", json!({"name": name, "arguments": arguments}));
        let answer =
            protocol::handle_external(&ctx, &peer, &broker, None, Some(root.path()), &request)
                .await
                .unwrap();
        assert_retired_media_unavailable(answer, name);
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    assert_eq!(notifications.load(Ordering::Relaxed), 0);
    assert!(broker.pending().is_empty());
}

#[tokio::test]
async fn activity_tools_are_listed_only_while_capture_is_on() {
    let pool = notes_pool().await;
    let off = tool_names(
        &request(
            &data(pool.clone(), ActivityAccess::Off),
            "tools/list",
            json!({}),
        )
        .await,
    );
    assert_eq!(
        off,
        vec![
            "search_notes",
            "get_note",
            "list_note_transcripts",
            "list_dictations",
            "list_memories"
        ]
    );
    let on = tool_names(&request(&data(pool, ActivityAccess::On), "tools/list", json!({})).await);
    assert_eq!(
        on,
        vec![
            "search_notes",
            "get_note",
            "list_note_transcripts",
            "list_dictations",
            "list_memories",
            "get_activity_timeline",
            "search_activity",
            "get_activity_stats",
            "get_active_session",
            "list_app_usage",
            "get_session_detail",
            "list_coding_agent_sessions",
            "get_day_summary",
            "get_day_panels",
            "get_day_schedule",
            "get_capture_health",
            "get_activity_report",
            "get_project_history",
            "get_activity_evidence",
            "get_focus_patterns",
            "get_context_switches",
            "get_agent_productivity",
            "get_rework_analysis",
            "get_behavior_trends",
        ]
    );
}

#[tokio::test]
async fn activity_tool_calls_refuse_while_capture_is_off() {
    let data = data(notes_pool().await, ActivityAccess::Off);
    let error = call(&data, "get_activity_timeline", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("Activity capture is off"), "{error}");
}

#[tokio::test]
async fn search_notes_returns_title_and_snippet_from_the_active_profile_only() {
    let data = data(notes_pool().await, ActivityAccess::Off);
    let found = call(&data, "search_notes", json!({ "query": "Zephyr" }))
        .await
        .unwrap();
    let notes = found["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1, "{found}");
    assert_eq!(notes[0]["id"], json!("note-roadmap"));
    assert_eq!(notes[0]["title"], json!("Roadmap sync"));
    assert_eq!(notes[0]["matchedIn"], json!("note"));
    assert!(notes[0]["snippet"]
        .as_str()
        .unwrap()
        .contains("ship the zephyr importer"));

    let by_transcript = call(&data, "search_notes", json!({ "query": "Alice" }))
        .await
        .unwrap();
    assert_eq!(by_transcript["notes"][0]["matchedIn"], json!("transcript"));
}

#[tokio::test]
async fn get_note_reads_the_note_and_transcript_but_not_another_profile() {
    let data = data(notes_pool().await, ActivityAccess::Off);
    let note = call(&data, "get_note", json!({ "id": "note-roadmap" }))
        .await
        .unwrap();
    assert_eq!(note["title"], json!("Roadmap sync"));
    assert!(note["content"].as_str().unwrap().contains("Friday"));
    assert!(note["transcript"].as_str().unwrap().contains("Alice"));
    assert_eq!(note["nextTranscriptOffset"], Value::Null);

    let error = call(&data, "get_note", json!({ "id": "note-other-profile" }))
        .await
        .unwrap_err();
    assert!(error.contains("note_not_found"), "{error}");
}

#[tokio::test]
async fn dictations_and_memories_stay_in_the_active_profile() {
    let pool = notes_pool().await;
    let data_on = data(pool.clone(), ActivityAccess::Off);
    let dictations = call(&data_on, "list_dictations", json!({})).await.unwrap();
    let texts: Vec<&str> = dictations["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts.len(), 2, "{dictations}");
    assert!(!texts.iter().any(|text| text.contains("work")));
    let filtered = call(&data_on, "list_dictations", json!({ "query": "zephyr" }))
        .await
        .unwrap();
    assert_eq!(filtered["count"], json!(1));

    let memories = call(&data_on, "list_memories", json!({})).await.unwrap();
    assert_eq!(memories["count"], json!(1));
    assert_eq!(
        memories["items"][0]["content"],
        json!("Prefers short summaries.")
    );

    let mut memory_off = data(pool, ActivityAccess::Off);
    memory_off.memory_enabled = false;
    let error = call(&memory_off, "list_memories", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("memory_disabled"), "{error}");
}

#[tokio::test]
async fn activity_tools_answer_with_exclusions_and_retention() {
    let (_dir, store) = activity_store().await;
    let pool = notes_pool().await;
    let open = |settings: ActivitySettings| ActivityAccess::Open {
        store: store.clone(),
        settings,
    };
    let data_all = data(pool.clone(), open(capture_on()));
    let range = json!({ "from": "2026-10-01T08:00:00Z", "to": "2026-10-01T12:00:00Z" });

    let timeline = call(&data_all, "get_activity_timeline", range.clone())
        .await
        .unwrap();
    let apps: Vec<&str> = timeline["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["app"].as_str().unwrap())
        .collect();
    assert_eq!(apps, vec!["Code", "Firefox", "1Password"]);
    let vault_id = timeline["sessions"][2]["id"].as_i64().unwrap();

    let usage = call(&data_all, "list_app_usage", range.clone())
        .await
        .unwrap();
    assert_eq!(
        usage["apps"][0],
        json!({ "app": "Code", "minutes": 5.0, "sessions": 1 })
    );
    let stats = call(&data_all, "get_activity_stats", range.clone())
        .await
        .unwrap();
    assert_eq!(stats["focusedMinutes"], json!(8.0));

    let detail = call(&data_all, "get_session_detail", json!({ "id": vault_id }))
        .await
        .unwrap();
    assert_eq!(detail["session"]["app"], json!("1Password"));
    assert_eq!(detail["windows"][0]["windowTitle"], json!("Vault"));

    let now = call(&data_all, "get_active_session", json!({}))
        .await
        .unwrap();
    let current = if now["session"].is_null() {
        &now["lastSession"]
    } else {
        &now["session"]
    };
    assert_eq!(current["app"], json!("1Password"), "{now}");

    let excluding = data(
        pool.clone(),
        open(ActivitySettings {
            ignored_apps: vec!["1Password".into()],
            ignored_domains: vec!["docs.rs".into()],
            ..capture_on()
        }),
    );
    let usage = call(&excluding, "list_app_usage", range.clone())
        .await
        .unwrap();
    let apps: Vec<&str> = usage["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| app["app"].as_str().unwrap())
        .collect();
    assert_eq!(apps, vec!["Code"]);
    let hidden = call(&excluding, "get_session_detail", json!({ "id": vault_id }))
        .await
        .unwrap_err();
    assert!(hidden.contains("activity_session_not_found"), "{hidden}");
    let searched = call(
        &excluding,
        "search_activity",
        json!({ "query": "zephyrine" }),
    )
    .await
    .unwrap();
    assert_eq!(searched["results"], json!([]));

    let mut expired = data(pool, open(capture_on()));
    expired.now = at(9, 8) + Duration::days(31);
    let gone = call(&expired, "get_session_detail", json!({ "id": vault_id }))
        .await
        .unwrap_err();
    assert!(gone.contains("activity_session_not_found"), "{gone}");
}

#[tokio::test]
async fn resources_give_the_current_context_and_the_guide() {
    let data = data(notes_pool().await, ActivityAccess::Off);
    let listed = request(&data, "resources/list", json!({})).await;
    let uris: Vec<&str> = listed["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|resource| resource["uri"].as_str().unwrap())
        .collect();
    assert_eq!(uris, vec!["clovy://context", "clovy://guide"]);

    let guide = request(&data, "resources/read", json!({ "uri": "clovy://guide" })).await;
    assert!(guide["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("search_notes"));
    let missing = request(&data, "resources/read", json!({ "uri": "clovy://nope" })).await;
    assert_eq!(missing["error"]["code"], json!(-32002));

    let context = request(&data, "resources/read", json!({ "uri": "clovy://context" })).await;
    let context: Value =
        serde_json::from_str(context["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    let local = at(9, 8).with_timezone(&Local);
    assert_eq!(context["date"], json!(local.format("%Y-%m-%d").to_string()));
    assert_eq!(context["time"], json!(local.format("%H:%M").to_string()));
    assert!(context["timeZone"]
        .as_str()
        .is_some_and(|zone| !zone.is_empty()));
}

#[tokio::test]
async fn context_uses_bound_session_and_hides_it_from_external_clients() {
    use super::tools::ToolCtx;
    use crate::approval_broker::testing::TestBroker;
    use crate::llm::cli::CliKind;
    let broker = TestBroker::new([]).await;
    let mut binding = broker.turn(CliKind::Claude, true).await;
    binding.surface = "home".into();
    // A retained legacy preference is not the current configured policy.
    sqlx::query::query("UPDATE agent_sessions SET approval_mode = 'bypass' WHERE id = ?")
        .bind(&binding.session_id)
        .execute(broker.pool())
        .await
        .unwrap();
    let data = data(broker.pool().clone(), ActivityAccess::Off);
    let message = json!({"jsonrpc":"2.0", "id":1, "method":"resources/read", "params":{"uri":"clovy://context"}});
    let external = protocol::handle(&data, &message).await.unwrap();
    let external: Value =
        serde_json::from_str(external["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert!(external.get("session").is_none());
    let ctx = ToolCtx {
        data: &data,
        app: None,
        binding: Some(&binding),
        broker: Some(broker.broker()),
    };
    let bound = protocol::handle_in(&ctx, &message).await.unwrap();
    let bound: Value =
        serde_json::from_str(bound["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(bound["session"]["id"], binding.session_id);
    assert_eq!(bound["session"]["runId"], binding.run_id);
    assert_eq!(bound["session"]["surface"], "home");
    assert_eq!(bound["session"]["approvalMode"], "approvals");
    assert_eq!(bound["session"]["effectiveApprovalMode"], "approvals");

    // Configuration changes apply to the next run, not this run's snapshot.
    sqlx::query::query("UPDATE agent_sessions SET safety_mode = 'unrestricted' WHERE id = ?")
        .bind(&binding.session_id)
        .execute(broker.pool())
        .await
        .unwrap();
    let changed = protocol::handle_in(&ctx, &message).await.unwrap();
    let changed: Value =
        serde_json::from_str(changed["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        changed["session"]["configuredExecutionPolicy"],
        "unrestricted"
    );
    assert_eq!(changed["session"]["approvalMode"], "bypass");
    assert_eq!(changed["session"]["effectiveApprovalMode"], "approvals");
}

#[test]
fn tool_failure_preserves_delivery_details_for_structured_and_text_clients() {
    let mut error = crate::domain::types::AppError::new("turn_expired", "The turn expired.");
    error.details = Some(json!({"effect":"completed_before_turn_revalidation","retrySafe":false}));
    let result = protocol::tool_error_for(&error);
    assert_eq!(result["isError"], true);
    assert_eq!(
        result["content"][0]["text"],
        "The turn expired. (turn_expired)"
    );
    assert_eq!(
        result["structuredContent"]["error"]["details"]["retrySafe"],
        false
    );
    let text: Value = serde_json::from_str(result["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        text["details"]["effect"],
        "completed_before_turn_revalidation"
    );
}

#[test]
fn context_reports_date_time_and_zone() {
    let now = chrono::FixedOffset::west_opt(3 * 3600)
        .unwrap()
        .with_ymd_and_hms(2026, 10, 4, 14, 5, 0)
        .unwrap()
        .with_timezone(&Local);
    let context = protocol::context_json(now, Some("America/Sao_Paulo".into()));
    assert_eq!(context["timeZone"], json!("America/Sao_Paulo"));
    assert_eq!(context["now"], json!(now.to_rfc3339()));
    assert_eq!(context["date"], json!(now.format("%Y-%m-%d").to_string()));
}

#[test]
fn configuration_snippets_point_at_the_bundled_relay() {
    let launch = launch(
        Path::new("/Applications/Clovy.app/Contents/Resources/native/bin/clovy-mcp"),
        Path::new("/Users/me/Library/Application Support/dev.guilhermexp.clovy/mcp"),
    );
    let claude = claude_code_config(&launch);
    assert_eq!(
        claude,
        json!({ "mcpServers": { "clovy": {
            "type": "stdio",
            "command": "/Applications/Clovy.app/Contents/Resources/native/bin/clovy-mcp",
            "args": ["--dir", "/Users/me/Library/Application Support/dev.guilhermexp.clovy/mcp"],
        }}})
    );
    assert_eq!(
        cursor_config(&launch)["mcpServers"]["clovy"]["command"],
        claude["mcpServers"]["clovy"]["command"]
    );
    assert_eq!(
        cursor_config(&launch)["mcpServers"]["clovy"].get("type"),
        None
    );
    #[cfg(not(windows))]
    assert_eq!(
        claude_code_command(&launch),
        "claude mcp add --scope user clovy -- /Applications/Clovy.app/Contents/Resources/native/bin/clovy-mcp --dir '/Users/me/Library/Application Support/dev.guilhermexp.clovy/mcp'"
    );
    #[cfg(windows)]
    assert_eq!(
        claude_code_command(&launch),
        "claude mcp add --scope user clovy -- '/Applications/Clovy.app/Contents/Resources/native/bin/clovy-mcp' '--dir' '/Users/me/Library/Application Support/dev.guilhermexp.clovy/mcp'"
    );
    assert_eq!(
        stdio::parse_dir(&["--dir".into(), "/tmp/x".into()]).unwrap(),
        Path::new("/tmp/x")
    );
    assert!(stdio::parse_dir(&[]).is_err());
}

#[cfg(windows)]
#[test]
fn windows_launch_uses_exe_and_powershell_literals_while_json_stays_structured() {
    let resources = Path::new(r"C:\Clovy's folder\resources");
    let exe = Path::new(r"C:\Clovy's folder\clovy.exe");
    let candidates = binary_candidates(Some(resources), Some(exe));
    assert_eq!(candidates[0], resources.join("native/bin/clovy-mcp.exe"));
    assert_eq!(candidates[1], exe.parent().unwrap().join("clovy-mcp.exe"));
    let launch = launch(&candidates[0], Path::new(r"C:\Data ' literal\mcp"));
    assert!(claude_code_command(&launch).contains("Clovy''s folder"));
    assert!(claude_code_command(&launch).ends_with("'C:\\Data '' literal\\mcp'"));
    let config = claude_code_config(&launch);
    assert_eq!(
        config["mcpServers"][SERVER_KEY]["args"][1],
        r"C:\Data ' literal\mcp"
    );
    assert_eq!(
        config["mcpServers"][SERVER_KEY]["command"],
        launch.command.display().to_string()
    );
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Collects what the relay writes to stdout.
#[derive(Clone, Default)]
pub(crate) struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        lock(&self.0).extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    /// Waits for `count` complete newline-delimited messages from the relay.
    /// The app serializes each message across writes on another thread.
    pub(crate) fn messages(&self, count: usize) -> Vec<Value> {
        for _ in 0..200 {
            let messages: Vec<Value> = lock(&self.0)
                .split_inclusive(|byte| *byte == b'\n')
                .take_while(|line| line.ends_with(b"\n"))
                .map(|line| serde_json::from_slice(line).unwrap())
                .collect();
            if messages.len() >= count {
                return messages;
            }
            std::thread::sleep(StdDuration::from_millis(25));
        }
        panic!("relay wrote fewer than {count} messages");
    }
}

pub(crate) fn by_id(messages: &[Value], id: i64) -> &Value {
    messages
        .iter()
        .find(|message| message["id"] == json!(id))
        .unwrap_or_else(|| panic!("no answer for id {id}: {messages:?}"))
}

#[cfg(any(unix, windows))]
pub(crate) fn handler_for(data: McpData) -> channel::Handler {
    let data = Arc::new(data);
    Arc::new(move |message: Value| {
        let data = Arc::clone(&data);
        Box::pin(async move { protocol::handle(&data, &message).await })
    })
}

pub(crate) async fn run_relay(dir: &Path, lines: &[Value]) -> Captured {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    let output = Captured::default();
    let (dir, sink) = (dir.to_path_buf(), output.clone());
    tokio::task::spawn_blocking(move || {
        stdio::relay(&dir, std::io::Cursor::new(input), Box::new(sink));
    })
    .await
    .unwrap();
    output
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(unix)]
async fn the_relay_answers_mcp_calls_through_the_authenticated_socket() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let listener = channel::Listener::start(
        &dir,
        handler_for(data(notes_pool().await, ActivityAccess::Off)),
    )
    .await
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&channel::socket_path(&dir)), 0o600);
    assert_eq!(mode(&channel::secret_path(&dir)), 0o600);

    let output = run_relay(
        &dir,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } } }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "search_notes", "arguments": { "query": "zephyr" } } }),
        ],
    )
    .await;
    let messages = output.messages(3);
    assert_eq!(
        by_id(&messages, 1)["result"]["serverInfo"]["name"],
        json!("clovy")
    );
    assert!(by_id(&messages, 2)["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == tools::SEARCH_NOTES));
    let found: Value = serde_json::from_str(
        by_id(&messages, 3)["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(found["notes"][0]["title"], json!("Roadmap sync"));
    listener.stop();
    assert!(!channel::socket_path(&dir).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(any(unix, windows))]
async fn the_relay_reports_a_server_that_is_off_or_never_enabled() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let lines = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "search_notes", "arguments": { "query": "x" } } }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    ];
    let never = run_relay(&dir, &lines).await.messages(3);
    assert_eq!(
        by_id(&never, 2)["result"]["content"][0]["text"],
        json!(stdio::NEVER_ENABLED_MESSAGE)
    );

    // Turned on once, then off: the secret stays, the socket is gone.
    let listener = channel::Listener::start(
        &dir,
        handler_for(data(notes_pool().await, ActivityAccess::Off)),
    )
    .await
    .unwrap();
    listener.stop_and_wait().await;
    let off = run_relay(&dir, &lines).await.messages(3);
    assert!(by_id(&off, 1)["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains(stdio::OFF_MESSAGE));
    assert_eq!(by_id(&off, 2)["result"]["isError"], json!(true));
    assert_eq!(
        by_id(&off, 2)["result"]["content"][0]["text"],
        json!(stdio::OFF_MESSAGE)
    );
    assert_eq!(
        by_id(&off, 3)["error"]["message"],
        json!(stdio::OFF_MESSAGE)
    );
}

/// `channel::connect`, retried while the app frees slots.
#[cfg(unix)]
async fn connect_eventually(dir: &Path) -> std::os::unix::net::UnixStream {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        for _ in 0..60 {
            if let Ok(stream) = channel::connect(&dir) {
                return stream;
            }
            std::thread::sleep(StdDuration::from_millis(50));
        }
        panic!("no authenticated connection within 3 s");
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(unix)]
async fn peers_that_never_authenticate_are_capped_and_closed_at_once() {
    use tokio::io::AsyncReadExt;
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let listener = channel::Listener::start(
        &dir,
        handler_for(data(notes_pool().await, ActivityAccess::Off)),
    )
    .await
    .unwrap();
    let socket = channel::socket_path(&dir);
    let mut idle = Vec::new();
    for _ in 0..channel::MAX_PENDING_HANDSHAKES {
        idle.push(tokio::net::UnixStream::connect(&socket).await.unwrap());
    }
    // Over the cap: closed right away, not held for the 5 s handshake.
    let mut extra = tokio::net::UnixStream::connect(&socket).await.unwrap();
    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(StdDuration::from_secs(2), extra.read(&mut byte))
        .await
        .expect("the extra peer is closed before the handshake timeout");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");

    // Once the silent peers go away, a real client gets in.
    drop(idle);
    drop(connect_eventually(&dir).await);
    listener.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(unix)]
async fn authenticated_connections_beyond_the_cap_are_turned_away_as_busy() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let listener = channel::Listener::start(
        &dir,
        handler_for(data(notes_pool().await, ActivityAccess::Off)),
    )
    .await
    .unwrap();
    let held_dir = dir.clone();
    let held = tokio::task::spawn_blocking(move || {
        (0..channel::MAX_CONNECTIONS)
            .map(|_| channel::connect(&held_dir).expect("within the cap"))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap();
    let extra_dir = dir.clone();
    let extra = tokio::task::spawn_blocking(move || channel::connect(&extra_dir))
        .await
        .unwrap();
    assert!(
        matches!(extra, Err(channel::ClientError::Busy)),
        "{extra:?}"
    );
    drop(held);
    drop(connect_eventually(&dir).await);
    listener.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(unix)]
async fn a_connection_gets_only_a_few_requests_answered_at_once() {
    use std::io::{BufRead, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let started = Arc::new(AtomicUsize::new(0));
    let handler: channel::Handler = {
        let (gate, started) = (Arc::clone(&gate), Arc::clone(&started));
        Arc::new(move |message: Value| {
            let (gate, started) = (Arc::clone(&gate), Arc::clone(&started));
            Box::pin(async move {
                started.fetch_add(1, Ordering::SeqCst);
                gate.acquire().await.unwrap().forget();
                Some(protocol::result_response(message["id"].clone(), json!({})))
            })
        })
    };
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let listener = channel::Listener::start(&dir, handler).await.unwrap();
    let stream = connect_eventually(&dir).await;
    let requests = 40;
    let mut writer = stream.try_clone().unwrap();
    tokio::task::spawn_blocking(move || {
        for id in 0..requests {
            writeln!(
                writer,
                "{}",
                json!({ "jsonrpc": "2.0", "id": id, "method": "ping" })
            )
            .unwrap();
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(StdDuration::from_millis(300)).await;
    // The app stopped reading at the cap instead of spawning 40 handlers.
    assert_eq!(
        started.load(Ordering::SeqCst),
        channel::MAX_IN_FLIGHT_PER_CONNECTION
    );

    gate.add_permits(requests);
    let answered = tokio::task::spawn_blocking(move || {
        stream
            .set_read_timeout(Some(StdDuration::from_secs(5)))
            .unwrap();
        let mut ids: Vec<i64> = std::io::BufReader::new(stream)
            .lines()
            .take(requests)
            .map(|line| {
                serde_json::from_str::<Value>(&line.unwrap()).unwrap()["id"]
                    .as_i64()
                    .unwrap()
            })
            .collect();
        ids.sort_unstable();
        ids
    })
    .await
    .unwrap();
    assert_eq!(answered, (0..requests as i64).collect::<Vec<_>>());
    listener.stop();
}

#[test]
fn context_uses_the_local_calendar_across_daylight_saving_changes() {
    use chrono_tz::America::{New_York, Santiago};
    // New York springs forward on 2026-03-08 at 02:00: that day has 23 hours.
    let after = New_York.with_ymd_and_hms(2026, 3, 9, 0, 30, 0).unwrap();
    let context = protocol::context_json(after, Some("America/New_York".into()));
    assert_eq!(context["date"], json!("2026-03-09"));
    assert_eq!(context["yesterday"], json!("2026-03-08"));
    assert_eq!(context["startOfToday"], json!("2026-03-09T00:00:00-04:00"));

    let during = New_York.with_ymd_and_hms(2026, 3, 8, 12, 0, 0).unwrap();
    let context = protocol::context_json(during, None);
    assert_eq!(context["utcOffset"], json!("-04:00"));
    assert_eq!(context["startOfToday"], json!("2026-03-08T00:00:00-05:00"));

    // Santiago skips midnight on 2026-09-06: the day starts at 01:00.
    let skipped = Santiago.with_ymd_and_hms(2026, 9, 6, 12, 0, 0).unwrap();
    let context = protocol::context_json(skipped, None);
    assert_eq!(context["startOfToday"], json!("2026-09-06T01:00:00-03:00"));
}

#[tokio::test]
async fn malformed_json_rpc_objects_get_invalid_request_errors() {
    let data = data(notes_pool().await, ActivityAccess::Off);
    for (message, id) in [
        (json!({ "jsonrpc": "2.0", "id": 1 }), json!(1)),
        (json!({ "jsonrpc": "2.0", "id": 2, "method": 7 }), json!(2)),
        (json!({ "id": 3, "method": "ping" }), json!(3)),
        (
            json!({ "jsonrpc": "2.0", "id": { "nested": 1 }, "method": "ping" }),
            Value::Null,
        ),
        (
            json!([{ "jsonrpc": "2.0", "id": 4, "method": "ping" }]),
            Value::Null,
        ),
    ] {
        let response = protocol::handle(&data, &message)
            .await
            .unwrap_or_else(|| panic!("no answer to {message}"));
        assert_eq!(
            response["error"]["code"],
            json!(protocol::INVALID_REQUEST),
            "{message}"
        );
        assert_eq!(response["id"], id, "{message}");
    }
    let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert!(protocol::handle(&data, &notification).await.is_none());
    let client_response = json!({ "jsonrpc": "2.0", "id": 5, "result": {} });
    assert!(protocol::handle(&data, &client_response).await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_relay_skips_an_oversized_line_and_keeps_answering() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let oversized = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"pad\":\"{}\"}}",
        "a".repeat(channel::MAX_LINE_BYTES)
    );
    let input = format!(
        "{oversized}\n{}\n{}\n",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 3 }),
    );
    let output = Captured::default();
    let (relay_dir, sink) = (dir.clone(), output.clone());
    tokio::task::spawn_blocking(move || {
        stdio::relay(&relay_dir, std::io::Cursor::new(input), Box::new(sink));
    })
    .await
    .unwrap();
    let messages = output.messages(3);
    assert_eq!(messages[0]["id"], Value::Null);
    assert_eq!(
        messages[0]["error"]["code"],
        json!(protocol::INVALID_REQUEST)
    );
    assert_eq!(
        messages[0]["error"]["message"],
        json!(stdio::TOO_LONG_MESSAGE)
    );
    assert_eq!(by_id(&messages, 2)["result"], json!({}));
    assert_eq!(
        by_id(&messages, 3)["error"]["code"],
        json!(protocol::INVALID_REQUEST)
    );
}

#[test]
fn mcp_switch_and_activity_saves_never_undo_each_other() {
    use crate::activity::engine::ActivityShared;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("activity-settings.json");
    let shared = Arc::new(ActivityShared::new(ActivitySettings::default()));
    let toggles = {
        let (shared, path) = (Arc::clone(&shared), path.clone());
        std::thread::spawn(move || {
            for index in 0..200 {
                shared
                    .update_settings(&path, |settings| settings.mcp_server = index % 2 == 1)
                    .unwrap();
            }
        })
    };
    let saves = {
        let (shared, path) = (Arc::clone(&shared), path.clone());
        std::thread::spawn(move || {
            for index in 0..200u32 {
                // What `activity_save_settings` does with a stale request.
                shared
                    .update_settings(&path, |current| {
                        *current = ActivitySettings {
                            mcp_server: current.mcp_server,
                            retention_days: index % 30 + 1,
                            ..ActivitySettings::default()
                        };
                    })
                    .unwrap();
            }
        })
    };
    toggles.join().unwrap();
    saves.join().unwrap();
    let stored = crate::activity::settings::load(&path);
    assert!(shared.settings().mcp_server && stored.mcp_server);
    assert_eq!(shared.settings().retention_days, 20);
    assert_eq!(stored.retention_days, 20);
}

#[tokio::test]
async fn activity_belongs_to_the_installation_while_notes_follow_the_partition() {
    let (_dir, store) = activity_store().await;
    let pool = notes_pool().await;
    let range = json!({ "from": "2026-10-01T08:00:00Z", "to": "2026-10-01T12:00:00Z" });
    let open = || ActivityAccess::Open {
        store: store.clone(),
        settings: capture_on(),
    };
    let default = data(pool.clone(), open());
    let mut work = data(pool, open());
    work.profile = "work".into();
    assert_eq!(
        call(&default, "get_activity_timeline", range.clone()).await,
        call(&work, "get_activity_timeline", range).await
    );
    let notes = call(&work, "search_notes", json!({ "query": "zephyr" }))
        .await
        .unwrap();
    assert_eq!(notes["notes"][0]["title"], json!("Zephyr budget"));
    assert_eq!(notes["count"], json!(1));
}

#[tokio::test]
async fn coding_agent_sessions_list_enabled_sources_newest_first_within_retention() {
    use crate::coding_agents::settings::CodingAgentSources;
    use crate::coding_agents::store::NewBlock;
    use crate::coding_agents::SourceId;
    let (_dir, store) = activity_store().await;
    let block = |source, session: &str, start: DateTime<Utc>, minutes_long: i64, sealed| NewBlock {
        source,
        session_id: session.into(),
        started_at: start,
        ended_at: start + Duration::minutes(minutes_long),
        cwd: Some("/Users/me/os-clovy".into()),
        project: Some("os-clovy".into()),
        title: Some(format!("{session} title")),
        first_prompt: Some(format!("{session} first prompt")),
        prompt_count: 3,
        reply_count: 4,
        active_seconds: 600,
        transcript: "SECRET TRANSCRIPT".into(),
        sealed,
    };
    for new in [
        block(SourceId::ClaudeCode, "claude-1", at(7, 0), 40, true),
        block(SourceId::Codex, "codex-1", at(8, 30), 30, false),
        block(SourceId::Cursor, "cursor-1", at(8, 0), 20, true),
        block(
            SourceId::ClaudeCode,
            "claude-old",
            at(7, 0) - Duration::days(40),
            30,
            true,
        ),
    ] {
        store
            .upsert_coding_agent_block(&new, at(9, 0))
            .await
            .unwrap();
    }
    let claude = store
        .coding_agent_blocks_between(at(6, 0), at(8, 0))
        .await
        .unwrap()
        .into_iter()
        .find(|block| block.session_id == "claude-1")
        .unwrap();
    store
        .record_coding_agent_summary(claude.id, "Fixed the relay.", "cli:claude", at(9, 0))
        .await
        .unwrap();
    let settings = ActivitySettings {
        coding_agents: CodingAgentSources {
            claude_code: true,
            codex: true,
            ..CodingAgentSources::default()
        },
        ..capture_on()
    };
    let data = data(
        notes_pool().await,
        ActivityAccess::Open {
            store: store.clone(),
            settings,
        },
    );

    let listed = call(
        &data,
        "list_coding_agent_sessions",
        json!({ "from": "2026-08-01T00:00:00Z", "to": "2026-10-01T12:00:00Z" }),
    )
    .await
    .unwrap();
    let sessions: Vec<&str> = listed["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["sessionId"].as_str().unwrap())
        .collect();
    // Cursor is turned off and the 40-day-old block is past retention.
    assert_eq!(sessions, vec!["codex-1", "claude-1"], "{listed}");
    assert_eq!(listed["blocks"][0]["agent"], json!("Codex"));
    assert_eq!(listed["blocks"][0]["state"], json!("live"));
    assert_eq!(
        listed["blocks"][0]["firstPrompt"],
        json!("codex-1 first prompt")
    );
    assert_eq!(listed["blocks"][1]["summary"], json!("Fixed the relay."));
    assert_eq!(listed["blocks"][1]["firstPrompt"], Value::Null);
    assert_eq!(listed["blocks"][1]["activeMinutes"], json!(10.0));
    assert!(!listed.to_string().contains("SECRET TRANSCRIPT"));

    let limited = call(&data, "list_coding_agent_sessions", json!({ "limit": 1 }))
        .await
        .unwrap();
    assert_eq!(limited["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(limited["totalBlocks"], json!(2));
    assert_eq!(limited["truncated"], json!(true));
    let end = call(
        &data,
        "list_coding_agent_sessions",
        json!({"limit":1,"cursor":limited["nextCursor"]}),
    )
    .await
    .unwrap();
    assert_eq!(end["blocks"][0], listed["blocks"][1]);
    assert_eq!(end["complete"], true);
    assert_eq!(end["truncated"], false);
}

#[tokio::test]
async fn day_summary_returns_stored_summary_workstreams_and_reports_or_empty_state() {
    use crate::day_intelligence::db as day_db;
    use crate::day_intelligence::db::NewHourReport;
    use crate::day_intelligence::hour::{ActivityPeriod, HourActivity};
    use crate::day_intelligence::summary::{DaySummaryDto, Insight, Standup, SummaryTrigger};
    use crate::day_intelligence::workstreams::{Create, FoldPlan};

    let (_dir, store) = activity_store().await;
    let pool = notes_pool().await;
    let day = "2026-10-01";

    // Seed hour report
    day_db::insert_hour_report(
        &store,
        &NewHourReport {
            hour: "2026-10-01T09".into(),
            day: day.into(),
            started_at: at(9, 0),
            ended_at: at(10, 0),
            active_minutes: 45,
            summary: "Worked on Zephyr importer".into(),
            activities: vec![
                HourActivity {
                    origin: Default::default(),
                    description: "Coding Zephyr".into(),
                    minutes: 40,
                    seconds: Some(2400),
                    periods: Some(vec![ActivityPeriod {
                        started_at: "2026-10-01T09:05:00.000000Z".into(),
                        ended_at: "2026-10-01T09:45:00.000000Z".into(),
                    }]),
                },
                HourActivity {
                    origin: Default::default(),
                    description: "Reading mail".into(),
                    minutes: 5,
                    seconds: Some(300),
                    periods: None,
                },
            ],
            distilled: "distilled text".into(),
            distill_stats: json!({"policy":crate::day_intelligence::pipeline::policy(&capture_on(),"default")}),
            locale: "en".into(),
            provider: "test-provider".into(),
            generated_at: at(10, 0),
        },
    )
    .await
    .unwrap();

    // Seed workstream
    day_db::apply_fold(
        &store,
        day,
        "2026-10-01T09",
        &FoldPlan {
            creates: vec![Create {
                title: "Zephyr importer".into(),
                summary: "Scaffolding importer".into(),
                minutes: 45,
                seconds: 2700,
                note: "Initial scaffold".into(),
                periods: Some(vec![ActivityPeriod {
                    started_at: "2026-10-01T09:05:00.000000Z".into(),
                    ended_at: "2026-10-01T09:50:00.000000Z".into(),
                }]),
                located_minutes: 30,
                located_seconds: 1800,
            }],
            appends: vec![],
        },
        at(10, 0),
    )
    .await
    .unwrap();

    // Seed day summary
    let summary_dto = DaySummaryDto {
        day: day.into(),
        headline: "Shipped Zephyr importer and reviewed PRs".into(),
        narrative: "Spent the morning developing the importer and the afternoon testing.".into(),
        insights: vec![Insight {
            title: "Deep focus".into(),
            text: "Long uninterrupted blocks in Code.".into(),
        }],
        standup: Standup {
            done: vec!["Zephyr importer".into()],
            in_progress: vec!["Testing".into()],
            blockers: vec![],
        },
        hours_covered: 1,
        locale: "en".into(),
        provider: "test-provider".into(),
        trigger: SummaryTrigger::Scheduled,
        generated_at: "2026-10-01T18:00:00Z".into(),
    };
    day_db::save_scoped_summary(
        &store,
        &summary_dto,
        Some(&crate::day_intelligence::pipeline::policy(
            &capture_on(),
            "default",
        )),
    )
    .await
    .unwrap();

    let open_data = McpData {
        notes: pool.clone(),
        profile: "default".into(),
        memory_enabled: true,
        activity: ActivityAccess::Open {
            store: store.clone(),
            settings: ActivitySettings {
                enabled: true,
                retention_days: 30,
                ..ActivitySettings::default()
            },
        },
        now: at(19, 0),
    };

    // 1. REAL tools/call for get_day_summary: asserting the summary fields come back
    let result = call(&open_data, "get_day_summary", json!({ "date": day }))
        .await
        .unwrap();
    assert_eq!(result["date"], json!(day));
    assert_eq!(result["state"], json!("ready"));
    let summary = &result["summary"];
    assert_eq!(
        summary["headline"],
        json!("Shipped Zephyr importer and reviewed PRs")
    );
    assert_eq!(
        summary["narrative"],
        json!("Spent the morning developing the importer and the afternoon testing.")
    );
    assert_eq!(summary["standup"]["done"], json!(["Zephyr importer"]));
    assert_eq!(summary["standup"]["inProgress"], json!(["Testing"]));
    assert_eq!(summary["insights"][0]["title"], json!("Deep focus"));
    assert_eq!(summary["hoursCovered"], json!(1));
    assert_eq!(summary["locale"], json!("en"));
    assert_eq!(summary["provider"], json!("test-provider"));
    assert_eq!(summary["trigger"], json!("scheduled"));

    let workstreams = result["workstreams"].as_array().unwrap();
    assert_eq!(workstreams.len(), 1);
    assert_eq!(workstreams[0]["title"], json!("Zephyr importer"));
    assert_eq!(workstreams[0]["minutes"], json!(45));
    assert_eq!(
        workstreams[0]["hours"][0]["periods"],
        json!([{"startedAt": "2026-10-01T09:05:00.000000Z", "endedAt": "2026-10-01T09:50:00.000000Z"}])
    );
    assert_eq!(workstreams[0]["hours"][0]["locatedMinutes"], json!(30));

    let reports = result["hourReports"].as_array().unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["hour"], json!("2026-10-01T09"));
    assert_eq!(reports[0]["activeMinutes"], json!(45));
    // Each activity carries where it happened, or null when only the hour
    // is known.
    assert_eq!(
        reports[0]["activities"][0]["periods"],
        json!([{"startedAt": "2026-10-01T09:05:00.000000Z", "endedAt": "2026-10-01T09:45:00.000000Z"}])
    );
    assert_eq!(reports[0]["activities"][1]["periods"], Value::Null);

    // Never includes raw distilled text
    assert!(!result.to_string().contains("distilled text"));

    // 2. Default date (omitted date defaults to today)
    let default_result = call(&open_data, "get_day_summary", json!({}))
        .await
        .unwrap();
    let today_str = open_data
        .now
        .with_timezone(&Local)
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(default_result["date"], json!(today_str));

    // 3. No summary -> clear empty state
    let empty_result = call(
        &open_data,
        "get_day_summary",
        json!({ "date": "2026-09-30" }),
    )
    .await
    .unwrap();
    assert_eq!(empty_result["date"], json!("2026-09-30"));
    assert_eq!(empty_result["state"], json!("not_generated"));
    assert!(empty_result["summary"].is_null());
    assert!(empty_result["reason"].is_string());

    // 4. Capture off -> activity_capture_off
    let off_data = McpData {
        notes: pool.clone(),
        profile: "default".into(),
        memory_enabled: true,
        activity: ActivityAccess::Off,
        now: at(19, 0),
    };
    let off_err = call(&off_data, "get_day_summary", json!({ "date": day }))
        .await
        .unwrap_err();
    assert!(off_err.contains("activity_capture_off"), "{off_err}");

    // 5. Invalid date -> isError
    let invalid_err = call(
        &open_data,
        "get_day_summary",
        json!({ "date": "not-a-date" }),
    )
    .await
    .unwrap_err();
    assert!(
        invalid_err.contains("mcp_invalid_arguments"),
        "{invalid_err}"
    );

    // 6. Respects retention (past retention returns empty state with past_retention)
    let past_result = call(
        &open_data,
        "get_day_summary",
        json!({ "date": "2026-08-01" }),
    )
    .await
    .unwrap();
    assert_eq!(past_result["state"], json!("past_retention"));
    assert!(past_result["summary"].is_null());
    assert!(past_result["workstreams"].as_array().unwrap().is_empty());
    assert!(past_result["hourReports"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn day_summary_preserves_exact_seconds_and_legacy_duration_fallbacks() {
    use crate::day_intelligence::db::{apply_fold, insert_hour_report, NewHourReport};
    use crate::day_intelligence::hour::{ActivityPeriod, HourActivity};
    use crate::day_intelligence::workstreams::{plan_fold, Placement};

    let (_dir, store) = activity_store().await;
    let day = "2026-10-01";
    let period = ActivityPeriod {
        started_at: "2026-10-01T09:00:00.000000Z".into(),
        ended_at: "2026-10-01T09:00:40.000000Z".into(),
    };
    let activities: Vec<HourActivity> = (1..=3)
        .map(|index| HourActivity {
            origin: Default::default(),
            description: format!("Short task {index}"),
            minutes: 1,
            seconds: Some(40),
            periods: (index == 1).then(|| vec![period.clone()]),
        })
        .collect();
    for hour in [8, 9] {
        insert_hour_report(
            &store,
            &NewHourReport {
                hour: format!("{day}T{hour:02}"),
                day: day.into(),
                started_at: at(hour, 0),
                ended_at: at(hour + 1, 0),
                active_minutes: 2,
                summary: "Short tasks".into(),
                activities: if hour == 9 {
                    activities.clone()
                } else {
                    Vec::new()
                },
                distilled: String::new(),
                distill_stats: json!({"policy":crate::day_intelligence::pipeline::policy(&capture_on(),"default")}),
                locale: "en".into(),
                provider: "test-provider".into(),
                generated_at: at(10, 0),
            },
        )
        .await
        .unwrap();
    }
    // A released report has no seconds field. An explicit zero in a newer
    // report must not fall back to its rounded minutes.
    query("UPDATE day_hour_reports SET activities_json = ? WHERE hour = ?")
        .bind(
            json!([
                {"description": "Legacy task", "minutes": 2},
                {"description": "Explicit zero", "minutes": 1, "seconds": 0}
            ])
            .to_string(),
        )
        .bind(format!("{day}T08"))
        .execute(store.pool())
        .await
        .unwrap();
    let placements: Vec<Placement> = (1..=3)
        .map(|index| Placement {
            workstream_id: 0,
            title: format!("Short task {index}"),
            summary: String::new(),
            activities: vec![index],
        })
        .collect();
    apply_fold(
        &store,
        day,
        &format!("{day}T09"),
        &plan_fold(&[], &activities, &placements),
        at(10, 0),
    )
    .await
    .unwrap();
    let legacy_id = query(
        "INSERT INTO day_workstreams (day, title, summary, first_hour, last_hour, created_at, updated_at)
         VALUES (?, 'Legacy work', 'Legacy work', '2026-10-01T08', '2026-10-01T08', 'x', 'x')",
    )
    .bind(day)
    .execute(store.pool())
    .await
    .unwrap()
    .last_insert_rowid();
    query(
        "INSERT INTO day_workstream_hours (workstream_id, hour, minutes, note, periods_json)
         VALUES (?, '2026-10-01T08', 2, 'Legacy task', ?)",
    )
    .bind(legacy_id)
    .bind(json!({"periods": [period], "locatedMinutes": 1}).to_string())
    .execute(store.pool())
    .await
    .unwrap();

    let open = data(
        notes_pool().await,
        ActivityAccess::Open {
            store,
            settings: capture_on(),
        },
    );
    let summary = call(&open, "get_day_summary", json!({"date": day}))
        .await
        .unwrap();
    let reports = summary["hourReports"].as_array().unwrap();
    let modern = &reports[1];
    assert_eq!(modern["activeMinutes"], json!(2));
    let durations: Vec<_> = modern["activities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|activity| (activity["minutes"].clone(), activity["seconds"].clone()))
        .collect();
    assert_eq!(durations, vec![(json!(1), json!(40)); 3]);
    let legacy_activities = &reports[0]["activities"];
    assert_eq!(legacy_activities[0]["minutes"], json!(2));
    assert_eq!(legacy_activities[0]["seconds"], json!(120));
    assert_eq!(legacy_activities[1]["minutes"], json!(1));
    assert_eq!(legacy_activities[1]["seconds"], json!(0));

    let workstreams = summary["workstreams"].as_array().unwrap();
    let durations: Vec<_> = workstreams
        .iter()
        .map(|workstream| (workstream["minutes"].clone(), workstream["seconds"].clone()))
        .collect();
    assert_eq!(
        durations,
        vec![
            (json!(1), json!(40)),
            (json!(1), json!(40)),
            (json!(1), json!(40)),
            (json!(2), json!(120)),
        ]
    );
    let hours: Vec<_> = workstreams
        .iter()
        .map(|workstream| {
            let hour = &workstream["hours"][0];
            (
                hour["minutes"].clone(),
                hour["seconds"].clone(),
                hour["locatedMinutes"].clone(),
                hour["locatedSeconds"].clone(),
            )
        })
        .collect();
    assert_eq!(
        hours,
        vec![
            (json!(1), json!(40), json!(1), json!(40)),
            (json!(1), json!(40), json!(0), json!(0)),
            (json!(1), json!(40), json!(0), json!(0)),
            (json!(2), json!(120), json!(1), json!(60)),
        ]
    );

    let panels = call(&open, "get_day_panels", json!({"date": day}))
        .await
        .unwrap();
    let durations: Vec<_> = panels["panels"]["workstreams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|workstream| (workstream["minutes"].clone(), workstream["seconds"].clone()))
        .collect();
    assert_eq!(
        durations,
        vec![
            (json!(1), json!(40)),
            (json!(1), json!(40)),
            (json!(1), json!(40)),
            (json!(2), json!(120)),
        ]
    );
}

#[tokio::test]
async fn day_panels_draw_the_day_from_filtered_activity_meetings_and_coding_agents() {
    use crate::coding_agents::settings::CodingAgentSources;
    use crate::coding_agents::store::NewBlock;
    use crate::coding_agents::SourceId;
    use crate::day_intelligence::db as day_db;
    use crate::day_intelligence::db::NewHourReport;
    use crate::day_intelligence::workstreams::{Create, FoldPlan};

    let (_dir, store) = activity_store().await;
    let pool = notes_pool().await;
    let local_day = at(9, 0).with_timezone(&Local).date_naive();
    let day = local_day.format("%Y-%m-%d").to_string();
    let nine = at(9, 0)
        .with_timezone(&Local)
        .format("%Y-%m-%dT%H")
        .to_string();

    // A 30-minute meeting in the open partition and one in another.
    for (id, note) in [
        ("rec-default", "note-roadmap"),
        ("rec-work", "note-other-profile"),
    ] {
        query("INSERT INTO recording_sessions (id, note_id, status, started_at, ended_at) VALUES (?, ?, 'completed', ?, ?)")
            .bind(id)
            .bind(note)
            .bind(at(8, 0).to_rfc3339())
            .bind(at(8, 30).to_rfc3339())
            .execute(&pool)
            .await
            .unwrap();
    }
    let block = |source, session: &str| NewBlock {
        source,
        session_id: session.into(),
        started_at: at(8, 40),
        ended_at: at(9, 0),
        cwd: None,
        project: Some("os-clovy".into()),
        title: None,
        first_prompt: None,
        prompt_count: 1,
        reply_count: 1,
        active_seconds: 600,
        transcript: String::new(),
        sealed: true,
    };
    for new in [
        block(SourceId::ClaudeCode, "claude-1"),
        block(SourceId::Cursor, "cursor-1"),
    ] {
        store
            .upsert_coding_agent_block(&new, at(9, 0))
            .await
            .unwrap();
    }
    // A workstream comes from folding an hour report.
    let settings = ActivitySettings {
        ignored_apps: vec!["1Password".into()],
        coding_agents: CodingAgentSources {
            claude_code: true,
            ..CodingAgentSources::default()
        },
        ..capture_on()
    };
    day_db::insert_hour_report(
        &store,
        &NewHourReport {
            hour: nine.clone(),
            day: day.clone(),
            started_at: at(9, 0),
            ended_at: at(10, 0),
            active_minutes: 7,
            summary: "Worked on Zephyr importer".into(),
            activities: vec![],
            distilled: String::new(),
            distill_stats: json!({"policy":crate::day_intelligence::pipeline::policy(&settings,"default")}),
            locale: "en".into(),
            provider: "test-provider".into(),
            generated_at: at(9, 8),
        },
    )
    .await
    .unwrap();
    day_db::apply_fold(
        &store,
        &day,
        &nine,
        &FoldPlan {
            creates: vec![Create {
                title: "Zephyr importer".into(),
                summary: "Scaffolding importer".into(),
                minutes: 1,
                seconds: 40,
                note: "Initial scaffold".into(),
                periods: None,
                located_minutes: 0,
                located_seconds: 0,
            }],
            appends: vec![],
        },
        at(9, 8),
    )
    .await
    .unwrap();

    let open = |settings: ActivitySettings| ActivityAccess::Open {
        store: store.clone(),
        settings,
    };
    let data_open = data(pool.clone(), open(settings.clone()));

    let result = call(&data_open, "get_day_panels", json!({ "date": day }))
        .await
        .unwrap();
    assert_eq!(result["date"], json!(day));
    assert_eq!(result["state"], json!("ready"));
    let panels = &result["panels"];
    // 1Password is excluded: Code (5 min) and Firefox (2 min) remain.
    assert_eq!(panels["focusedMinutes"], json!(7.0), "{result}");
    let apps: Vec<&str> = panels["topApps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| app["app"].as_str().unwrap())
        .collect();
    assert_eq!(apps, vec!["Code", "Firefox"]);
    assert!(!panels["categories"].as_array().unwrap().is_empty());
    let hours = panels["hours"].as_array().unwrap();
    assert!(hours.len() >= 23, "{result}");
    let at_nine = hours
        .iter()
        .find(|hour| hour["hour"] == json!(nine))
        .unwrap();
    assert_eq!(at_nine["focusedMinutes"], json!(7.0));
    assert_eq!(
        panels["workstreams"],
        json!([{ "id": panels["workstreams"][0]["id"], "title": "Zephyr importer", "minutes": 1, "seconds": 40 }])
    );
    // Only the open partition's meeting; only the source turned on.
    assert_eq!(panels["meetings"], json!({ "count": 1, "minutes": 30.0 }));
    assert_eq!(
        panels["codingAgents"],
        json!({ "blocks": 1, "activeMinutes": 10.0 })
    );

    // Today by default.
    let today = call(&data_open, "get_day_panels", json!({})).await.unwrap();
    assert_eq!(today["date"], json!(day));

    // The retention floor cuts the day: activity and coding-agent blocks
    // before it are gone; a day wholly before it is past retention.
    let mut later = data(pool.clone(), open(settings.clone()));
    later.now = at(9, 8) + Duration::days(i64::from(settings.retention_days));
    let floored = call(&later, "get_day_panels", json!({ "date": day }))
        .await
        .unwrap();
    assert_eq!(floored["state"], json!("ready"));
    assert_eq!(floored["panels"]["focusedMinutes"], json!(0.0), "{floored}");
    assert_eq!(floored["panels"]["codingAgents"]["blocks"], json!(0));
    later.now += Duration::days(2);
    let past = call(&later, "get_day_panels", json!({ "date": day }))
        .await
        .unwrap();
    assert_eq!(past["state"], json!("past_retention"));
    assert_eq!(past["panels"], Value::Null);

    let invalid = call(
        &data_open,
        "get_day_panels",
        json!({ "date": "01/10/2026" }),
    )
    .await
    .unwrap_err();
    assert!(invalid.contains("mcp_invalid_arguments"), "{invalid}");
    let off = call(
        &data(pool, ActivityAccess::Off),
        "get_day_panels",
        json!({}),
    )
    .await
    .unwrap_err();
    assert!(off.contains("activity_capture_off"), "{off}");
}

#[tokio::test]
async fn day_schedule_reports_the_summary_time_and_notification_settings() {
    use crate::activity::settings::{ActivityNotificationSettings, DaySummarySettings, QuietHours};
    let (_dir, store) = activity_store().await;
    let pool = notes_pool().await;
    let settings = ActivitySettings {
        day_summary: DaySummarySettings {
            time: "07:30".into(),
        },
        notifications: ActivityNotificationSettings {
            enabled: false,
            quiet_hours: QuietHours {
                enabled: true,
                start: "23:00".into(),
                end: "07:00".into(),
            },
        },
        ..capture_on()
    };
    let open = data(
        pool.clone(),
        ActivityAccess::Open {
            store: store.clone(),
            settings,
        },
    );
    assert_eq!(
        call(&open, "get_day_schedule", json!({})).await.unwrap(),
        json!({
            "summaryTime": "07:30",
            "notifications": {
                "enabled": false,
                "quietHours": { "enabled": true, "start": "23:00", "end": "07:00" },
            },
        })
    );
    let off = call(
        &data(pool, ActivityAccess::Off),
        "get_day_schedule",
        json!({}),
    )
    .await
    .unwrap_err();
    assert!(off.contains("activity_capture_off"), "{off}");
}

#[tokio::test]
async fn day_summary_cannot_return_a_report_from_a_different_policy() {
    use crate::day_intelligence::db::{insert_hour_report, NewHourReport};
    let (_dir, store) = activity_store().await;
    let day = "2026-10-01";
    insert_hour_report(
        &store,
        &NewHourReport {
            hour: format!("{day}T09"),
            day: day.into(),
            started_at: at(9, 0),
            ended_at: at(10, 0),
            active_minutes: 30,
            summary: "Previous partition".into(),
            activities: vec![],
            distilled: String::new(),
            distill_stats: json!({"policy":"different-partition"}),
            locale: "en".into(),
            provider: "fake".into(),
            generated_at: at(10, 0),
        },
    )
    .await
    .unwrap();
    let open = data(
        notes_pool().await,
        ActivityAccess::Open {
            store,
            settings: capture_on(),
        },
    );
    let reply = call(&open, "get_day_summary", json!({"date":day}))
        .await
        .unwrap();
    assert_eq!(reply["hourReports"], json!([]));
    assert!(!reply.to_string().contains("Previous partition"));
}

#[tokio::test]
async fn retention_stage5_mcp_second_month_before_and_after_cleanup_has_no_recoverable_content() {
    let (dir, store) = activity_store().await;
    let settings:ActivitySettings=serde_json::from_value(json!({"enabled":true,"retentionDays":30,"structuredRetention":"months12","dailyRetention":"months24"})).unwrap();
    let mut ctx = data(
        notes_pool().await,
        ActivityAccess::Open {
            store: store.clone(),
            settings: settings.clone(),
        },
    );
    let range = json!({"from":at(8,0),"to":at(12,0)});
    let live = call(&ctx, "get_activity_timeline", range.clone())
        .await
        .unwrap();
    let id = live["sessions"][1]["id"].as_i64().unwrap();
    query("INSERT INTO day_summaries(day,headline,narrative,insights_json,standup_json,hours_covered,locale,provider,trigger,generated_at)
          VALUES('2026-10-01','SensitiveHeadline','zephyrine','[]','{}',1,'en','test','manual','2026-10-01T19:00:00Z')").execute(store.pool()).await.unwrap();
    ctx.now = at(12, 0) + Duration::days(65);
    for pass in 0..2 {
        if pass == 1 {
            store.sweep(ctx.now, &settings).await.unwrap();
        }
        let timeline = call(&ctx, "get_activity_timeline", range.clone())
            .await
            .unwrap();
        let stats = call(&ctx, "get_activity_stats", range.clone())
            .await
            .unwrap();
        let usage = call(&ctx, "list_app_usage", range.clone()).await.unwrap();
        let search = call(&ctx, "search_activity", json!({"query":"zephyrine"}))
            .await
            .unwrap();
        let panels = call(&ctx, "get_day_panels", json!({"date":"2026-10-01"}))
            .await
            .unwrap();
        let summary = call(&ctx, "get_day_summary", json!({"date":"2026-10-01"}))
            .await
            .unwrap();
        assert!(call(&ctx, "get_session_detail", json!({"id":id}))
            .await
            .is_err());
        assert_eq!(timeline["sessions"], json!([]));
        assert_eq!(timeline["originExpired"], true);
        assert_eq!(stats["focusedMinutes"], 8.0);
        assert_eq!(search["results"], json!([]));
        assert_eq!(panels["panels"]["originExpired"], true);
        assert_eq!(panels["panels"]["focusedMinutes"], 8.0);
        assert_eq!(summary["state"], "origin_expired");
        assert_eq!(summary["foregroundMs"], 480000);
        assert_eq!(summary["summary"], Value::Null);
        let export = store
            .debug_export(dir.path(), ctx.now, 500, &settings, || true)
            .await
            .unwrap();
        let body = std::fs::read_to_string(export.path).unwrap();
        let combined = json!([timeline, stats, usage, search, panels, summary, body]).to_string();
        for sensitive in [
            "zephyrine",
            "SensitiveHeadline",
            "docs.rs",
            "Vault",
            "1Password",
            "Firefox",
            "os-clovy",
            "fn run_pass",
            "Rust FTS",
        ] {
            assert!(!combined.contains(sensitive), "{sensitive}");
        }
    }
}

pub(crate) const REPORT_TOOLS: [&str; 9] = [
    "get_capture_health",
    "get_activity_report",
    "get_project_history",
    "get_activity_evidence",
    "get_focus_patterns",
    "get_context_switches",
    "get_agent_productivity",
    "get_rework_analysis",
    "get_behavior_trends",
];

pub(crate) fn month_range() -> Value {
    json!({"from":"2026-09-01T00:00:00Z","to":"2026-10-01T00:00:00Z","timeZone":"UTC"})
}

// Synthetic host only. Exactly eight observed dates, the final two half days.
// Session 1 straddles the range, 299/300 tie across a page and 2198 spans midnight.
pub(crate) async fn month_fixture() -> (tempfile::TempDir, McpData) {
    use crate::activity::store::timestamp;
    let root = tempfile::tempdir().unwrap();
    let store = ActivityStore::open(
        &root.path().join(ACTIVITY_DB_FILE),
        &MemoryKeyStore::default(),
    )
    .await
    .unwrap();
    let now = at(0, 0);
    let start = now - Duration::days(30);
    let mut tx = store.pool().begin().await.unwrap();
    for day in 0..8 {
        let a = start + Duration::days(day);
        let b = a + Duration::hours(if day < 6 { 24 } else { 12 });
        query("INSERT INTO capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms) VALUES(?,?,'local','recording','intelligent',1,0,0)")
        .bind(a.timestamp_millis()).bind(b.timestamp_millis()).execute(&mut *tx).await.unwrap();
    }
    for id in 1..=2198i64 {
        let n = if id == 300 { 297 } else { id - 2 };
        let (a, seconds) = match id {
            1 => (start - Duration::seconds(1), 2),
            2198 => (start + Duration::days(1) - Duration::seconds(1), 2),
            _ => (
                start + Duration::days(n / 275) + Duration::seconds(10 + 2 * (n % 275)),
                1,
            ),
        };
        query("INSERT INTO timeline_sessions(id,app_name,started_at,ended_at,duration_ms,first_frame_id,last_frame_id,frame_count,status,category,confidence) VALUES(?,?,?,?,?,0,0,1,'closed','coding',1)")
        .bind(id).bind(if id%2==0 {"Code"} else {"Docs"}).bind(timestamp(a)).bind(timestamp(a+Duration::seconds(seconds))).bind(seconds*1000).execute(&mut *tx).await.unwrap();
    }
    for id in 1..=351i64 {
        let a = start + Duration::days(9) + Duration::minutes(7 * id);
        query("INSERT INTO timeline_gaps(id,started_at,ended_at,duration_ms,kind) VALUES(?,?,?,360000,'idle')")
        .bind(id).bind(timestamp(a)).bind(timestamp(a+Duration::minutes(6))).execute(&mut *tx).await.unwrap();
    }
    query("INSERT INTO activity_intents(label,start_ms,end_ms,resume_ms) VALUES('Build',?,?,0)")
        .bind(start.timestamp_millis())
        .bind(now.timestamp_millis())
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let notes = notes_pool().await;
    query("DELETE FROM dictation_history")
        .execute(&notes)
        .await
        .unwrap();
    for n in 0..9 {
        query("INSERT INTO dictation_history(id,text,language,provider,created_at,profile) VALUES(?, 'private-dictation', 'en','fixture',?,?)")
            .bind(format!("take-{n}")).bind(timestamp(now-Duration::days(n%8)-Duration::hours(1))).bind(if n==8 {"work"} else {"default"}).execute(&notes).await.unwrap();
    }
    (
        root,
        McpData {
            now,
            ..data(
                notes,
                ActivityAccess::Open {
                    store,
                    settings: ActivitySettings {
                        retention_days: 60,
                        ..capture_on()
                    },
                },
            )
        },
    )
}

#[tokio::test]
async fn activity_stage6_month_agrees_with_today_without_extending_screen_coverage() {
    let (_dir, host) = month_fixture().await;
    let ActivityAccess::Open { store, settings } = &host.activity else {
        unreachable!()
    };
    let today = crate::activity::timeline::timeline_view(
        store,
        settings,
        host.now - Duration::days(30),
        host.now,
        host.now,
    )
    .await
    .unwrap();
    let report = call(&host, "get_activity_report", month_range())
        .await
        .unwrap();
    assert_eq!(report["totals"]["foregroundMs"], 2_198_000);
    assert_eq!(report["totals"]["foregroundMs"], today.report.foreground_ms);
    assert_eq!(
        report["coverage"]["basicMs"],
        today.report.coverage.basic_ms
    );
    assert_eq!(report["coverage"]["recordedDays"], 8);
    assert_eq!(report["coverage"]["partialDays"], 2);
    assert_eq!(report["coverage"]["basicMs"], 604_800_000);
    assert_eq!(report["coverage"]["eligibleMs"], 2_592_000_000_i64);
    assert_eq!(report["sources"]["dictations"]["recordedDays"], 7);
    assert_eq!(report["sources"]["dictations"]["count"], 7);
    assert_eq!(report["sources"]["screen"]["state"], "partial");
    assert_eq!(report["timeZone"], "UTC");
    assert!(!report.to_string().contains("private-dictation"));
    for view in ["events", "tags", "sessions", "report"] {
        let mut args = month_range();
        args["view"] = json!(view);
        args["app"] = json!("Code");
        args["project"] = json!("Build");
        args["tag"] = json!("Build");
        let value = call(&host, "get_activity_report", args.clone())
            .await
            .unwrap();
        // 1,098 even IDs between 2 and 2197. 300 loses its tie to
        // 299, and the midnight crossing adds two seconds to Code.
        assert_eq!(value["totals"]["foregroundMs"], 1_099_000, "{view}");
        let code = today
            .stats
            .top_apps
            .iter()
            .find(|a| a.app_name == "Code")
            .unwrap();
        assert_eq!(value["totals"]["foregroundMs"], code.duration_ms);
        assert!(value[if view == "report" { "sessions" } else { view }]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()));
        args["tag"] = json!("other");
        assert_eq!(
            call(&host, "get_activity_report", args).await.unwrap()["totals"]["foregroundMs"],
            0
        );
    }
}

#[tokio::test]
async fn activity_stage6_evidence_is_reauthorized_without_disclosing_why_it_disappeared() {
    let (_dir, mut host) = month_fixture().await;
    let history = call(&host, "get_project_history", month_range())
        .await
        .unwrap();
    let mut args = month_range();
    args["reference"] = history["facts"][0]["reference"].clone();
    let name = "get_activity_evidence";
    assert_eq!(
        call(&host, name, args.clone()).await.unwrap()["evidence"]["certainty"],
        "confirmed"
    );
    let mut by_id = args.clone();
    by_id["project"] = history["facts"][0]["project"].clone();
    let authorized = call(&host, name, by_id).await.unwrap();
    assert_eq!(authorized["evidence"]["source"], "local");
    let mut forged = args.clone();
    forged["reference"] = json!("forged-private-id");
    let unavailable = call(&host, name, forged).await.unwrap();
    assert_eq!(unavailable, json!({"state":"unavailable"}));
    host.profile = "work".into();
    assert_eq!(call(&host, name, args.clone()).await.unwrap(), unavailable);
    host.profile = "default".into();
    let mut wrong = args.clone();
    wrong["project"] = json!("another");
    assert_eq!(call(&host, name, wrong).await.unwrap(), unavailable);
    host.now += Duration::days(80);
    assert_eq!(call(&host, name, args.clone()).await.unwrap(), unavailable);
    host.now -= Duration::days(80);
    let ActivityAccess::Open { settings, .. } = &mut host.activity else {
        unreachable!()
    };
    settings.ignored_apps.push("Docs".into());
    assert_eq!(call(&host, name, args.clone()).await.unwrap(), unavailable);
    let ActivityAccess::Open { store, settings } = &mut host.activity else {
        unreachable!()
    };
    settings.ignored_apps.clear();
    query("DELETE FROM timeline_sessions WHERE id=1")
        .execute(store.pool())
        .await
        .unwrap();
    assert_eq!(call(&host, name, args).await.unwrap(), unavailable);
}

#[tokio::test]
async fn activity_stage6_legacy_detail_and_app_usage_continue() {
    let (_dir, host) = month_fixture().await;
    let ActivityAccess::Open { store, .. } = &host.activity else {
        unreachable!()
    };
    for i in 0..31 {
        query("INSERT INTO timeline_session_windows(session_id,window_title,first_seen_at,last_seen_at,frame_count) SELECT id,?,started_at,ended_at,1 FROM timeline_sessions WHERE id=12")
        .bind(format!("window-{i:02}")).execute(store.pool()).await.unwrap();
    }
    for (tool, mut args, key, expected) in [
        ("get_session_detail", json!({"id":12}), "windows", 31),
        (
            "list_app_usage",
            json!({"from":"2026-09-01T00:00:00Z","to":"2026-10-01T00:00:00Z","limit":1}),
            "apps",
            2,
        ),
    ] {
        let first = call(&host, tool, args.clone()).await.unwrap();
        assert_eq!(first["hasMore"], true);
        args["cursor"] = first["nextCursor"].clone();
        let second = call(&host, tool, args).await.unwrap();
        assert_eq!(second["complete"], true);
        let rows = first[key]
            .as_array()
            .unwrap()
            .iter()
            .chain(second[key].as_array().unwrap())
            .map(Value::to_string)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(rows.len(), expected);
    }
}

#[tokio::test]
async fn activity_stage6_summary_first_page_preserves_legacy_preview_and_offers_tail() {
    let (_dir, host) = month_fixture().await;
    let ActivityAccess::Open { store, settings } = &host.activity else {
        unreachable!()
    };
    let policy = crate::day_intelligence::pipeline::policy(settings, "default");
    query("INSERT INTO day_summaries VALUES('2026-09-02','Title',?,'[]',?,1,'en','test','manual','2026-09-02T20:00:00Z')")
        .bind("界".repeat(20001)).bind(json!({"policy":policy,"done":[],"in_progress":[],"blockers":[]}).to_string()).execute(store.pool()).await.unwrap();
    let first = call(&host, "get_day_summary", json!({"date":"2026-09-02"}))
        .await
        .unwrap();
    assert_eq!(first["truncated"], true);
    assert_eq!(first["hasMore"], true);
    let last = call(
        &host,
        "get_day_summary",
        json!({"date":"2026-09-02","cursor":first["nextCursor"]}),
    )
    .await
    .unwrap();
    assert_eq!(last["continuations"][0]["text"], "界");
    assert_eq!(last["complete"], true);
}

#[tokio::test]
async fn activity_stage6_health_separates_empty_measurement_expiration_failure_and_unknown() {
    let (_dir, host) = month_fixture().await;
    let ActivityAccess::Open { store, .. } = &host.activity else {
        unreachable!()
    };
    let health = "get_capture_health";
    for (date, state) in [
        ("2026-09-01", "measured"),
        ("2026-09-08", "partial"),
        ("2026-09-20", "unavailable"),
        ("2025-11-10", "expired"),
    ] {
        let args = json!({"from":format!("{date}T00:00:00Z"),"to":format!("{date}T23:59:59Z"),"timeZone":"UTC"});
        assert_eq!(call(&host, health, args).await.unwrap()["state"], state);
    }
    let a = host.now - Duration::hours(1);
    query("INSERT INTO capture_intervals(start_ms,end_ms,source,reason,content,reduced,clock_ms) VALUES(?,?,'local','storage',0,0,0)")
        .bind(a.timestamp_millis()).bind(host.now.timestamp_millis()).execute(store.pool()).await.unwrap();
    let args = json!({"from":a.to_rfc3339(),"to":host.now.to_rfc3339(),"timeZone":"UTC"});
    let failed = call(&host, health, args).await.unwrap();
    assert_eq!(failed["state"], "failure");
    assert_eq!(failed["coverage"]["failureMs"], 3_600_000);
    let empty = call(
        &host,
        "get_activity_report",
        json!({"from":"2026-09-01T20:00:00Z","to":"2026-09-01T21:00:00Z","timeZone":"UTC"}),
    )
    .await
    .unwrap();
    assert_eq!(empty["totals"]["foregroundMs"], 0);
    assert_eq!(empty["sources"]["screen"]["state"], "measured");
    let zoned = call(
        &host,
        health,
        json!({"from":"2026-09-10T00:00:00Z","to":"2026-09-11T00:00:00Z","timeZone":"Asia/Tokyo"}),
    )
    .await
    .unwrap();
    assert!(zoned["gaps"][0]["startedAt"]
        .as_str()
        .unwrap()
        .ends_with("+09:00"));
}

#[tokio::test]
async fn activity_stage6_changed_dictation_policy_invalidates_report_and_raw_expiry_refuses_cursor()
{
    let (_dir, mut host) = month_fixture().await;
    let mut args = month_range();
    let first = call(&host, "get_activity_report", args.clone())
        .await
        .unwrap();
    args["cursor"] = first["nextCursor"].clone();
    query(
        "INSERT INTO dictation_retention(profile,days,floor_ms,revision) VALUES('default',30,0,1)",
    )
    .execute(&host.notes)
    .await
    .unwrap();
    assert!(call(&host, "get_activity_report", args)
        .await
        .unwrap_err()
        .contains("activity_cursor_invalid"));
    let mut original = month_range();
    let first = call(&host, "get_activity_report", original.clone())
        .await
        .unwrap();
    original["cursor"] = first["nextCursor"].clone();
    host.now += Duration::days(60);
    assert!(call(&host, "get_activity_report", original)
        .await
        .unwrap_err()
        .contains("activity_cursor_invalid"));
}

#[tokio::test]
async fn activity_stage6_summary_large_standup_over_single_envelope_makes_progress() {
    let (_dir, host) = month_fixture().await;
    let ActivityAccess::Open { store, settings } = &host.activity else {
        unreachable!()
    };
    let policy = crate::day_intelligence::pipeline::policy(settings, "default");
    let done: Vec<String> = (0..100)
        .map(|i| format!("{i}{}", "語".repeat(15_000)))
        .collect();
    query("INSERT INTO day_summaries VALUES('2026-09-02','Title','Body','[]',?,1,'en','test','manual','2026-09-02T20:00:00Z')")
        .bind(json!({"policy":policy,"done":done,"in_progress":[],"blockers":[]}).to_string()).execute(store.pool()).await.unwrap();
    let mut args = json!({"date":"2026-09-02"});
    let mut read = vec![];
    for i in 0..8 {
        let page = call(&host, "get_day_summary", args.clone()).await.unwrap();
        if i == 0 {
            read.extend(
                page["summary"]["standup"]["done"]
                    .as_array()
                    .unwrap()
                    .clone(),
            );
            assert_eq!(page["hasMore"], true);
        }
        for row in page["continuations"].as_array().unwrap() {
            assert_eq!(row["path"], "/summary/standup/done");
            assert_eq!(row["index"], read.len());
            read.push(row["value"].clone());
        }
        if page["complete"] == true {
            break;
        }
        args["cursor"] = page["nextCursor"].clone();
    }
    assert_eq!(read.len(), done.len());
    assert!(read.iter().zip(&done).all(|(a, b)| a == b));
}
pub(crate) fn link_test_source(host: &mut McpData) {
    use crate::activity::sources::{Kind, Scope, Source};
    let ActivityAccess::Open { store, settings } = &host.activity else {
        unreachable!()
    };
    let mut scope = Scope::new("default");
    scope.enable(Source::Zeron);
    let at = (host.now - chrono::Duration::days(30)).timestamp_millis() + 10_000;
    let bindings = [
        (0, Kind::Run, "one"),
        (100, Kind::Wait, "one"),
        (200, Kind::Approval, "one"),
        (300, Kind::Run, "one"),
        (400, Kind::Failed, "one"),
        (500, Kind::Run, "two"),
        (600, Kind::Result, "two"),
        (700, Kind::Reopened, "two"),
    ]
    .into_iter()
    .map(|(ms, kind, run)| {
        (
            2,
            scope
                .zeron("private-project", "private-task", Some(run), kind, at + ms)
                .unwrap(),
        )
    })
    .collect();
    host.activity = ActivityAccess::Linked {
        store: store.clone(),
        settings: settings.clone(),
        scope,
        bindings,
    };
}

#[tokio::test]
async fn activity_stage6_continues_ranked_matches_and_multibyte_excerpts() {
    let (_dir, host) = month_fixture().await;
    let ActivityAccess::Open { store, .. } = &host.activity else {
        unreachable!()
    };
    let body = "語🎧ê".repeat(1475);
    query("INSERT INTO timeline_search (window_title,browser_url,body,session_id,seen_at)
           SELECT 'synthetic','',?,id,started_at FROM timeline_sessions WHERE id BETWEEN 2 AND 54 ORDER BY id")
        .bind(&body).execute(store.pool()).await.unwrap();
    query("UPDATE timeline_sessions SET search_rowid_first=1,search_rowid_last=1 WHERE id=2")
        .execute(store.pool())
        .await
        .unwrap();
    let mut args = json!({"query":"synthetic","limit":50});
    let first = call(&host, "search_activity", args.clone()).await.unwrap();
    assert_eq!(first["totalResults"], 53);
    assert_eq!(first["results"].as_array().unwrap().len(), 50);
    args["cursor"] = first["nextCursor"].clone();
    let end = call(&host, "search_activity", args).await.unwrap();
    assert_eq!(end["complete"], true);
    let matches: Vec<_> = [first, end]
        .iter()
        .flat_map(|p| p["results"].as_array().unwrap())
        .map(|r| r["sessionId"].as_i64().unwrap())
        .collect();
    assert_eq!(matches, (2..=54).rev().collect::<Vec<_>>());
    let mut args = json!({"id":2});
    let mut text = String::new();
    for i in 0..4 {
        let page = call(&host, "get_session_detail", args.clone())
            .await
            .unwrap();
        if i == 0 {
            text.push_str(page["textExcerpt"].as_str().unwrap());
            assert_eq!(text.chars().count(), 1500);
        } else {
            let part = &page["continuations"][0];
            assert_eq!(part["path"], "/textExcerpt");
            assert_eq!(part["offset"], text.chars().count());
            text.push_str(part["text"].as_str().unwrap());
        }
        if page["complete"] == true {
            break;
        }
        args["cursor"] = page["nextCursor"].clone();
    }
    assert!(text == body);
    eprintln!(
        "ranked matches=53 pages=[50,3] excerptChars={} reassembled=true",
        text.chars().count()
    );
}
