use super::*;
use clovy_lib::activity::{store::timestamp, timeline::timeline_view};
use sqlx::row::Row;
const LABEL: &str = "=Soma, “ação”";
async fn export(dir: &Path, view: &str, format: &str) -> std::process::Output {
    let args = [
        "activity",
        view,
        "--from",
        RANGE_FROM,
        "--to",
        "2026-10-01T09:00:00Z",
        "--app",
        "Code",
        "--project",
        LABEL,
        "--tag",
        LABEL,
        "--time-zone",
        "UTC",
        "--format",
        format,
    ];
    let result = tokio::time::timeout(
        StdDuration::from_secs(30),
        Command::new(env!("CARGO_BIN_EXE_clovy-mcp"))
            .args(args)
            .arg("--dir")
            .arg(dir)
            .env_remove("OS_CLOVY_USE_PROD_DATA_DIR")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    println!(
        "clovy-mcp {} --dir <fixture> => {} ({} bytes)",
        args.join(" "),
        result.status,
        result.stdout.len()
    );
    result
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_cli_real_pages_match_today_and_respect_filters() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let keys = MemoryKey::default();
    let path = root.path().join(ACTIVITY_DB_FILE);
    let store = ActivityStore::open(&path, &keys).await.unwrap();
    // Only the test host provisions the synthetic fixture.
    let db = sqlx_sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx_sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .pragma("key", format!("\"x'{}'\"", keys.slot().as_ref().unwrap())),
        )
        .await
        .unwrap();
    let mut tx = db.begin().await.unwrap();
    let start = at(8, 0);
    for id in 1..=322_i64 {
        let a = start + Duration::seconds(2 * id);
        query(
            "INSERT INTO timeline_sessions(
                id,app_name,started_at,ended_at,duration_ms,first_frame_id,
                last_frame_id,frame_count,status,category,confidence)
             VALUES(?,?,?,?,1000,0,0,1,'closed','coding',1)",
        )
        .bind(id)
        .bind(if id == 322 { "excluded" } else { "Code" })
        .bind(timestamp(a))
        .bind(timestamp(a + Duration::seconds(1)))
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    query("INSERT INTO activity_intents(label,start_ms,end_ms,resume_ms) VALUES(?,?,?,0)")
        .bind(LABEL)
        .bind(start.timestamp_millis())
        .bind(at(9, 0).timestamp_millis())
        .execute(&mut *tx)
        .await
        .unwrap();
    query(
        "INSERT INTO
         capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms)
         VALUES(?,?,'local','recording','basic',0,0,0)",
    )
    .bind(start.timestamp_millis())
    .bind(at(9, 0).timestamp_millis())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let settings = ActivitySettings {
        ignored_apps: vec!["excluded".into()],
        ..Default::default()
    };
    let today = timeline_view(&store, &settings, start, at(9, 0), at(9, 8))
        .await
        .unwrap();
    assert_eq!(today.report.foreground_ms, 321000);
    let notes = notes_pool().await;
    query("UPDATE dictation_history SET created_at=?")
        .bind(timestamp(at(8, 1)))
        .execute(&notes)
        .await
        .unwrap();
    let version = || async {
        query("PRAGMA data_version")
            .fetch_one(&db)
            .await
            .unwrap()
            .get::<i64, _>(0)
    };
    let before = version().await;
    let changes = |pool: SqlitePool| async move {
        query("SELECT total_changes()")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get::<i64, _>(0)
    };
    let notes_before = changes(notes.clone()).await;
    let preferences = serde_json::to_value(&settings).unwrap();
    let host = Arc::new(McpData {
        notes,
        profile: "default".into(),
        memory_enabled: true,
        activity: ActivityAccess::Open { store, settings },
        now: at(9, 8),
    });
    let h = host.clone();
    let broker = Arc::new(
        clovy_lib::approval_broker::external::ExternalApprovalBroker::new(
            || Some("default".to_owned()),
            || {},
            StdDuration::from_secs(10),
        ),
    );
    let auth = broker.clone();
    let service: channel::AuthenticatedHandler = Arc::new(move |message, connection| {
        let h = h.clone();
        let auth = auth.clone();
        Box::pin(async move {
            let channel::Connection::External(peer) = connection else {
                panic!("external client required")
            };
            protocol::handle_external(&ToolCtx::unbound(&h), &peer, &auth, None, None, &message)
                .await
        })
    });
    let listener = channel::Listener::start(&dir, service).await.unwrap();
    let mut client = Client::spawn(&dir).await;
    for view in ["report", "events", "sessions", "tags"] {
        let output = export(&dir, view, "json").await;
        assert!(
            output.status.success() && !output.stdout.is_empty(),
            "missing {view} export"
        );
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        let first = client
            .call(
                "get_activity_report",
                json!({
                    "from": RANGE_FROM, "to": "2026-10-01T09:00:00Z", "timeZone": "UTC",
                    "view": view, "app": "Code", "project": LABEL, "tag": LABEL
                }),
            )
            .await
            .unwrap();
        assert_eq!(doc["totals"], first["totals"]);
        assert_eq!(doc["coverage"], first["coverage"]);
        assert_eq!(doc["coverage"]["basicMs"], today.report.coverage.basic_ms);
        assert_eq!(doc["totals"]["foregroundMs"], 321000);
        assert_eq!(doc["sources"]["dictations"]["count"], 1);
        assert_eq!(doc["complete"], true);
        assert!(!doc.to_string().contains("Call Bruno"));
        assert!(!doc.to_string().contains("Zephyr"));
        if view == "tags" {
            assert_eq!(doc["tags"], json!([{"tag":LABEL,"foregroundMs":321000}]))
        } else {
            let (key, id) = if view == "events" {
                ("events", "sessionId")
            } else {
                ("sessions", "id")
            };
            let ids: Vec<_> = doc[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s[id].as_i64().unwrap())
                .collect();
            assert_eq!(ids, (1..=321).collect::<Vec<_>>());
            assert_eq!(ids, today.sessions.iter().map(|s| s.id).collect::<Vec<_>>());
        }
        println!(
            "{} totals={} coverage={}",
            view, doc["totals"], doc["coverage"]
        );
    }
    let csv = export(&dir, "sessions", "csv").await;
    assert!(csv.status.success());
    let csv = String::from_utf8(csv.stdout).unwrap();
    let mut records = csv.lines();
    assert!(records.next().unwrap().starts_with("collection,id,"));
    assert!(records.next().unwrap().starts_with("report,"));
    for id in 1..=321 {
        assert!(records
            .next()
            .unwrap()
            .starts_with(&format!("sessions,\"{id}\",")));
    }
    assert!(records.next().is_none());
    println!("CSV sessions IDs=1..321, one metadata row");
    for format in ["csv", "text"] {
        let output = export(&dir, "tags", format).await;
        let s = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success() && s.contains("321000") && s.contains(LABEL),
            "{s}"
        );
        if format == "csv" {
            assert_eq!(s.matches(LABEL).count(), 1);
            assert!(s.contains("\"'=Soma, “ação”\""));
        }
        println!("{s}");
    }
    assert_eq!(version().await, before);
    let ActivityAccess::Open { settings, .. } = &host.activity else {
        unreachable!()
    };
    assert_eq!(serde_json::to_value(settings).unwrap(), preferences);
    assert_eq!(changes(host.notes.clone()).await, notes_before);
    println!("Unchanged activity data_version, notes total_changes and preferences");
    // Force a byte cut before the count limit, plus Unicode continuations.
    let long = "界".repeat(35000);
    query("UPDATE timeline_sessions SET app_name=?,bundle_id='Code' WHERE id<=45")
        .bind(&long)
        .execute(&db)
        .await
        .unwrap();
    let v = version().await;
    let output = export(&dir, "sessions", "json").await;
    assert!(output.status.success() && output.stdout.len() > channel::MAX_LINE_BYTES);
    let assembled: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(assembled["sessions"].as_array().unwrap().len(), 321);
    for i in 0..45 {
        assert_eq!(
            assembled["sessions"][i]["app"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            35000
        );
    }
    assert_eq!(assembled["totals"]["foregroundMs"], 321000);
    assert_eq!(version().await, v);
    println!("45 x 35000 Unicode characters reassembled among 321 sessions");
    client.close().await;
    listener.stop();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_cli_rejects_partial_invalid_or_revoked_page_without_output() {
    for fault in [
        "cursor",
        "revoked",
        "missing",
        "offset",
        "disconnect",
        "duplicate",
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = channel::channel_dir(root.path());
        let service: channel::Handler = Arc::new(move |msg| {
            Box::pin(async move {
                let mut doc = json!({"view":"tags","timeZone":"UTC","from":RANGE_FROM,"to":"2026-10-01T09:00:00Z","revision":0,"coverage":{},"sources":{},"limitations":[],"totalTags":1,"tags":[{"tag":"private","foregroundMs":1}],"totals":{"foregroundMs":1},"complete":false,"hasMore":true,"truncated":true,"nextCursor":"abc"});
                if fault == "duplicate" {
                    doc["totalTags"] = json!(2);
                }
                if msg["params"]["arguments"]["cursor"].is_string() {
                    if fault == "revoked" {
                        return Some(protocol::result_response(
                            msg["id"].clone(),
                            protocol::tool_error("access revoked"),
                        ));
                    }
                    doc["tags"] = json!([]);
                    doc.as_object_mut().unwrap().remove("totals");
                    if fault != "cursor" {
                        doc["complete"] = json!(true);
                        doc["truncated"] = json!(false);
                        doc["hasMore"] = json!(false);
                        doc["nextCursor"] = Value::Null;
                    }
                    if fault == "duplicate" {
                        doc["tags"] = json!([{"tag":"private","foregroundMs":1}]);
                    }
                    if fault == "missing" {
                        doc["totalTags"] = json!(2);
                    }
                    if fault == "offset" {
                        doc["continuations"] =
                            json!([{"path":"/tags/0/tag","offset":90,"text":"!"}]);
                    }
                    if fault == "disconnect" {
                        return Some(json!({}));
                    }
                }
                Some(protocol::result_response(
                    msg["id"].clone(),
                    json!({"content":[{"type":"text","text":doc.to_string()}]}),
                ))
            })
        });
        let listener = channel::Listener::start(&dir, service).await.unwrap();
        let output = export(&dir, "tags", "json").await;
        assert!(
            !output.status.success()
                && output.stdout.is_empty()
                && String::from_utf8_lossy(&output.stderr).contains("incomplete"),
            "{fault}"
        );
        listener.stop();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_cli_multibyte_continuations_and_formula_safe_csv() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let service: channel::Handler = Arc::new(move |msg| {
        Box::pin(async move {
            let cursor = msg["params"]["arguments"]["cursor"].as_str();
            let mut doc = json!({"view":"tags","timeZone":"UTC","from":RANGE_FROM,"to":"2026-10-01T09:00:00Z","revision":0,"coverage":{},"sources":{},"limitations":[],"totalTags":1,"tags":[],"complete":false,"hasMore":true,"truncated":true,"nextCursor":"part1"});
            match cursor {
                None => {
                    doc["totals"] = json!({"foregroundMs":1});
                    doc["tags"] = json!([{"tag":"=α","foregroundMs":1}]);
                }
                Some("part1") => {
                    doc["continuations"] =
                        json!([{"path":"/tags/0/tag","offset":2,"text":"🍀,\"x\"\n"}]);
                    doc["nextCursor"] = json!("part2");
                }
                _ => {
                    doc["continuations"] = json!([{"path":"/tags/0/tag","offset":8,"text":"β"}]);
                    doc["complete"] = json!(true);
                    doc["truncated"] = json!(false);
                    doc["hasMore"] = json!(false);
                    doc["nextCursor"] = Value::Null;
                }
            }
            Some(protocol::result_response(
                msg["id"].clone(),
                json!({"content":[{"type":"text","text":doc.to_string()}]}),
            ))
        })
    });
    let listener = channel::Listener::start(&dir, service).await.unwrap();
    let out = export(&dir, "tags", "csv").await;
    let csv = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success() && csv.contains("\"'=α🍀,\"\"x\"\"\nβ\""),
        "{csv}"
    );
    listener.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_cli_keeps_the_first_cut_when_retention_clock_advances() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let service: channel::Handler = Arc::new(move |msg| {
        Box::pin(async move {
            let first = msg["params"]["arguments"]["cursor"].is_null();
            let mut doc = json!({"view":"tags","timeZone":"UTC","from":RANGE_FROM,"to":"2026-10-01T09:00:00Z","revision":0,"coverage":{},"sources":{"dictations":{"availableFrom":if first{"2026-09-24T09:08:00.012Z"}else{"2026-09-24T09:08:00.050Z"},"count":2}},"limitations":[],"totalTags":2,"tags":[{"tag":if first{"one"}else{"two"},"foregroundMs":1}],"complete":!first,"hasMore":first,"truncated":first,"nextCursor":if first{Some("2")}else{None}});
            if first {
                doc["totals"] = json!({"foregroundMs":2})
            }
            Some(protocol::result_response(
                msg["id"].clone(),
                json!({"content":[{"type":"text","text":doc.to_string()}]}),
            ))
        })
    });
    let listener = channel::Listener::start(&dir, service).await.unwrap();
    let out = export(&dir, "tags", "json").await;
    assert!(out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["tags"].as_array().unwrap().len(), 2);
    assert_eq!(doc["totals"]["foregroundMs"], 2);
    listener.stop();
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_cli_interrupted_during_second_page_never_emits_partial_json() {
    let root = tempfile::tempdir().unwrap();
    let dir = channel::channel_dir(root.path());
    let ready = Arc::new(tokio::sync::Notify::new());
    let signal = ready.clone();
    let service: channel::Handler = Arc::new(move |message| {
        let signal = signal.clone();
        Box::pin(async move {
            if message["params"]["arguments"]["cursor"].is_string() {
                signal.notify_one();
                return std::future::pending().await;
            }
            let doc = json!({"view":"tags","timeZone":"UTC","from":RANGE_FROM,"to":"2026-10-01T09:00:00Z","revision":0,"coverage":{},"sources":{},"limitations":[],"totalTags":2,"tags":[{"tag":"x","foregroundMs":1}],"totals":{"foregroundMs":2},"complete":false,"hasMore":true,"truncated":true,"nextCursor":"next"});
            Some(protocol::result_response(
                message["id"].clone(),
                json!({"content":[{"type":"text","text":doc.to_string()}]}),
            ))
        })
    });
    let listener = channel::Listener::start(&dir, service).await.unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_clovy-mcp"))
        .arg("--dir")
        .arg(&dir)
        .args(["activity", "tags", "--format", "json"])
        .env_remove("OS_CLOVY_USE_PROD_DATA_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(StdDuration::from_secs(5), ready.notified())
        .await
        .unwrap();
    // This child is blocked in our handler and has not yet been reaped.
    assert_eq!(
        unsafe { libc::kill(child.id().unwrap() as i32, libc::SIGINT) },
        0
    );
    let result = child.wait_with_output().await.unwrap();
    assert_eq!(result.status.code(), Some(130));
    assert!(
        result.stdout.is_empty() && String::from_utf8_lossy(&result.stderr).contains("incomplete")
    );
    listener.stop();
}
