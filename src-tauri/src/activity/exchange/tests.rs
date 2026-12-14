use crate::activity::{
    key::MemoryKeyStore,
    settings::ActivitySettings,
    store::{timestamp, ActivityStore, StoreError},
    timeline,
};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::{query::query, row::Row};

const HEADER: &str = "start,end,seconds,app,bundle_id,title,path,url,tags";
const ROW: &str =
    "2026-12-13T23:55:00Z,2026-12-14T00:10:00Z,900,\"Código, IDE\",dev.code,\"A \"\"β\"\"\nB\",/tmp/synthetic,,\"A,B\"";
fn start() -> DateTime<Utc> {
    "2026-12-13T23:55:00Z".parse().unwrap()
}
fn now() -> DateTime<Utc> {
    start() + Duration::hours(1)
}
fn request(rows: &str) -> Value {
    json!({
        "action": "preview", "csv": format!("{HEADER}\r\n{rows}\r\n"),
        "from": "2026-12-13T23:55", "to": "2026-12-14T00:55",
        "timeZone": "UTC", "device": "M1 fixture"
    })
}
async fn local(store: &ActivityStore, a: i64, b: i64) {
    let lo = start() + Duration::seconds(a);
    let hi = start() + Duration::seconds(b);
    query(
        "INSERT INTO timeline_sessions(
          app_name,bundle_id,started_at,ended_at,duration_ms,first_frame_id,
          last_frame_id,frame_count,status,category,confidence)
         VALUES('Editor','dev.code',?,?,?,0,0,1,'closed','coding',1)",
    )
    .bind(timestamp(lo))
    .bind(timestamp(hi))
    .bind((b - a) * 1000)
    .execute(store.pool())
    .await
    .unwrap();
    query(
        "INSERT INTO
         capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms)
         VALUES(?,?,'local','recording','basic',0,0,0)",
    )
    .bind(lo.timestamp_millis())
    .bind(hi.timestamp_millis())
    .execute(store.pool())
    .await
    .unwrap();
}
async fn fixture() -> (tempfile::TempDir, ActivityStore) {
    let root = tempfile::tempdir().unwrap();
    let s = ActivityStore::open(&root.path().join("test.sqlite"), &MemoryKeyStore::default())
        .await
        .unwrap();
    local(&s, 0, 600).await;
    (root, s)
}
async fn call(
    s: &ActivityStore,
    settings: &ActivitySettings,
    r: Value,
) -> Result<Value, StoreError> {
    super::execute(
        s,
        settings,
        "default",
        now(),
        serde_json::from_value(r).unwrap(),
        || true,
    )
    .await
}
async fn run(s: &ActivityStore, r: Value) -> Value {
    call(s, &ActivitySettings::default(), r).await.unwrap()
}
async fn approve(s: &ActivityStore, mut r: Value) -> Value {
    let p = run(s, r.clone()).await;
    r["action"] = json!("confirm");
    r["token"] = p["token"].clone();
    r
}
async fn coverage(s: &ActivityStore) -> (i64, i64, i64) {
    let v = timeline::timeline_view(s, &ActivitySettings::default(), start(), now(), now())
        .await
        .unwrap();
    let c = v.report.coverage;
    assert_eq!(v.report.interaction_ms, 0);
    (
        c.basic_ms,
        c.imported_only_ms,
        (c.combined.unwrap() * c.eligible_ms as f64).round() as i64,
    )
}
#[tokio::test]
async fn compare_only_common_clock_without_writes_or_private_labels() {
    let (_dir, s) = fixture().await;
    let invalid = ROW.replace(",900,", ",902,");
    let denied = ROW
        .replace("Código, IDE", "denied")
        .replace("A ", "Incognito ");
    let ambiguous = ROW.replace("00Z", "00");
    let missing = ROW.replace("dev.code", "");
    let inverted = ROW
        .replace("23:55:00", "23:58:00")
        .replace("2026-12-14", "2026-12-13");
    let alt = ROW
        .replace("dev.code", "dev.other")
        .replace("Código, IDE", "Outro")
        .replace("00:10:00", "00:02:00")
        .replace(",900,", ",420,");
    let rows = [
        ROW, ROW, &alt, &invalid, &denied, &ambiguous, &missing, &inverted,
    ]
    .join("\r\n");
    let mut watcher = s.pool().acquire().await.unwrap();
    async fn version(conn: &mut sqlx_sqlite::SqliteConnection) -> i64 {
        query("PRAGMA data_version")
            .fetch_one(conn)
            .await
            .unwrap()
            .get::<i64, _>(0)
    }
    let before = version(&mut watcher).await;
    let p = run(&s, request(&rows)).await;
    println!(
        "preview apps={} eligible={} s overlap={} s duplicates={} errors={} denied={}",
        p["apps"],
        p["recoverableSeconds"],
        p["overlapSeconds"],
        p["duplicates"],
        p["errors"],
        p["denied"]
    );
    assert_eq!(p["duplicates"], 1);
    assert_eq!(p["errors"], 3);
    assert_eq!(p["denied"], 2);
    assert!(!p.to_string().contains("Incognito"));
    assert!(!p.to_string().contains("dev.other"));
    assert_eq!(p["overlapSeconds"], 420);
    // A denied row covers the otherwise importable five minutes.
    assert_eq!(p["recoverableSeconds"], 0);
    assert_eq!(
        run(&s, request(&format!("{ROW}\n{ROW}\n{alt}"))).await["recoverableSeconds"],
        300
    );
    assert_eq!(p["apps"][0]["app"], "Código, IDE");
    assert_eq!(p["apps"][0]["agreeSeconds"], 600);
    assert_eq!(p["apps"][1]["differSeconds"], 420);
    drop(p);
    assert_eq!(version(&mut watcher).await, before);
    assert_eq!(coverage(&s).await, (600000, 0, 600000));
}
#[tokio::test]
async fn offsets_dst_ambiguity_header_quoting_and_duration_tolerance() {
    let (_dir, s) = fixture().await;
    let ok = ROW
        .replace("23:55:00Z", "20:55:00-03:00")
        .replace(",900,", ",899,");
    assert_eq!(run(&s, request(&ok)).await["recoverableSeconds"], 300);
    for (field, value) in [
        ("timeZone", "EST?"),
        ("from", "2026-12-14T01:00"),
        ("csv", "start,end\na,b"),
        ("csv", &format!("{HEADER}\n\"unfinished")),
        ("device", " "),
    ] {
        let mut r = request(ROW);
        r[field] = json!(value);
        assert!(call(&s, &Default::default(), r).await.is_err());
    }
    let mut r = request(ROW);
    r["timeZone"] = json!("America/New_York");
    r["from"] = json!("2026-11-01T01:30");
    assert!(call(&s, &Default::default(), r).await.is_err());
}
#[tokio::test]
async fn import_replay_second_batch_later_local_and_selective_undo() {
    let (_dir, s) = fixture().await;
    let first = approve(&s, request(ROW)).await;
    let result = run(&s, first.clone()).await;
    assert_eq!(result["addedSeconds"], 300);
    assert_eq!(coverage(&s).await, (600000, 300000, 900000));
    assert_eq!(run(&s, first).await["addedSeconds"], 0);
    assert_eq!(run(&s, request(ROW)).await["recoverableSeconds"], 0);
    let second = ROW
        .replace("00:10:00", "00:15:00")
        .replace(",900,", ",1200,");
    let batch = run(&s, approve(&s, request(&second)).await).await;
    assert_eq!(batch["addedSeconds"], 300);
    local(&s, 630, 690).await;
    assert_eq!(coverage(&s).await, (660000, 540000, 1200000));
    run(&s, json!({"action":"undo","id":result["id"]})).await;
    assert_eq!(coverage(&s).await, (660000, 300000, 960000));
    let list = run(&s, json!({"action":"list"})).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], batch["id"]);
}
#[tokio::test]
async fn recheck_revocation_conflict_and_erasure_before_commit() {
    let (_dir, s) = fixture().await;
    let confirm = approve(&s, request(ROW)).await;
    let mut settings = ActivitySettings::default();
    settings.ignored_apps.push("dev.code".into());
    assert!(call(&s, &settings, confirm.clone()).await.is_err());
    settings.enabled = false;
    assert!(call(&s, &settings, confirm.clone()).await.is_err());
    let a = start().timestamp_millis() + 600000;
    query("INSERT INTO activity_removals VALUES(33,?,?)")
        .bind(a)
        .bind(a + 60000)
        .execute(s.pool())
        .await
        .unwrap();
    assert!(call(&s, &Default::default(), confirm).await.is_err());
    assert_eq!(run(&s, request(ROW)).await["recoverableSeconds"], 240);
    let alt = ROW
        .replace("dev.code", "dev.other")
        .replace("Código, IDE", "Outro");
    assert_eq!(
        run(&s, request(&format!("{ROW}\n{alt}"))).await["recoverableSeconds"],
        0
    );
    assert_eq!(coverage(&s).await, (600000, 0, 600000));
}
#[tokio::test]
async fn abort_mid_batch_rolls_back_and_retry_recovers() {
    let (_dir, s) = fixture().await;
    let a = start().timestamp_millis() + 700000;
    query("INSERT INTO activity_removals VALUES(33,?,?)")
        .bind(a)
        .bind(a + 60000)
        .execute(s.pool())
        .await
        .unwrap();
    let confirm = approve(&s, request(ROW)).await;
    assert_eq!(run(&s, request(ROW)).await["recoverableSeconds"], 240);
    query(
        "CREATE TRIGGER abort_second BEFORE INSERT ON trace_spans WHEN (SELECT COUNT(*) FROM
         trace_spans)>0 BEGIN SELECT RAISE(ABORT,'synthetic'); END",
    )
    .execute(s.pool())
    .await
    .unwrap();
    assert!(call(&s, &Default::default(), confirm.clone())
        .await
        .is_err());
    assert_eq!(run(&s, json!({"action":"list"})).await, json!([]));
    assert_eq!(coverage(&s).await, (600000, 0, 600000));
    query("DROP TRIGGER abort_second")
        .execute(s.pool())
        .await
        .unwrap();
    assert_eq!(run(&s, confirm).await["addedSeconds"], 240);
    assert_eq!(coverage(&s).await, (600000, 240000, 840000));
}

#[tokio::test]
async fn policy_blockers_subtract_only_protected_seconds() {
    let (_dir, s) = fixture().await;
    let base = start().timestamp_millis() + 600000;
    for (i, reason) in [
        "off",
        "protected_video",
        "excluded",
        "manual",
        "work_hours",
        "locked",
        "sleep",
        "low_disk",
        "unavailable",
    ]
    .iter()
    .enumerate()
    {
        let a = base + 10000 * i as i64;
        query(
            "INSERT INTO
         capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms)
         VALUES(?,?,'local',?,NULL,0,0,0)",
        )
        .bind(a)
        .bind(a + 10000)
        .bind(reason)
        .execute(s.pool())
        .await
        .unwrap();
    }
    query("INSERT INTO pauses(started_at,ended_at,reason) VALUES(?,?,'manual')")
        .bind(timestamp(start() + Duration::seconds(690)))
        .bind(timestamp(start() + Duration::seconds(700)))
        .execute(s.pool())
        .await
        .unwrap();
    let edit = json!({
        "edit": {"kind": "correction", "fromMs": base+100000, "toMs": base+110000, "splitMs": null},
        "records": []
    });
    query("INSERT INTO activity_revisions(action,from_ms,to_ms,edit) VALUES('edit',?,?,?)")
        .bind(base + 100000)
        .bind(base + 110000)
        .bind(edit.to_string())
        .execute(s.pool())
        .await
        .unwrap();
    assert_eq!(run(&s, request(ROW)).await["recoverableSeconds"], 200);
    let mut settings = ActivitySettings::default();
    settings.work_hours.enabled = true;
    settings.work_hours.days.clear();
    assert_eq!(
        call(&s, &settings, request(ROW)).await.unwrap()["recoverableSeconds"],
        0
    );
    settings.work_hours.enabled = false;
    settings.retention_floors.insert(
        crate::activity::settings::Layer::Raw,
        start() + Duration::seconds(850),
    );
    assert_eq!(
        call(&s, &settings, request(ROW)).await.unwrap()["recoverableSeconds"],
        50
    );
}

#[tokio::test]
async fn binding_revocation_expiry_and_explicit_removal() {
    let (_dir, s) = fixture().await;
    let r = approve(&s, request(ROW)).await;
    let settings = ActivitySettings::default();
    let consent = std::cell::Cell::new(true);
    assert!(super::execute(
        &s,
        &settings,
        "default",
        now(),
        serde_json::from_value(r.clone()).unwrap(),
        || consent.replace(false)
    )
    .await
    .is_err());
    assert!(super::execute(
        &s,
        &settings,
        "other",
        now(),
        serde_json::from_value(r.clone()).unwrap(),
        || true
    )
    .await
    .is_err());
    assert_eq!(run(&s, json!({"action":"list"})).await, json!([]));
    run(&s, r).await;
    let mut changed = settings.clone();
    changed.ignored_apps.push("DEV.CODE".into());
    let v = timeline::timeline_view(&s, &changed, start(), now(), now())
        .await
        .unwrap();
    assert_eq!(v.report.coverage.imported_only_ms, 0);
    assert_eq!(
        call(&s, &changed, json!({"action":"list"})).await.unwrap(),
        json!([])
    );
    let mut tx = s.pool().begin().await.unwrap();
    crate::activity::store::erase_interval(
        &mut tx,
        &settings,
        75,
        start() + Duration::seconds(650),
        start() + Duration::seconds(720),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(coverage(&s).await, (600000, 230000, 830000));
    assert_eq!(run(&s, request(ROW)).await["recoverableSeconds"], 0);
    s.sweep(now() + Duration::days(31), &settings)
        .await
        .unwrap();
    assert_eq!(run(&s, json!({"action":"list"})).await, json!([]));
}

#[tokio::test]
async fn denied_context_cannot_appear_in_preview_or_bridge_private_time() {
    let (_dir, s) = fixture().await;
    for denied in [
        ROW.replace("Código, IDE", "Safari"),
        ROW.replace("dev.code", "com.google.Chrome"),
        ROW.replace("A \"\"β\"\"\nB", "Unavailable"),
        ROW.replace(",,", ",https://private.invalid,"),
    ] {
        let p = run(&s, request(&denied)).await;
        assert_eq!(p["denied"], 1);
        assert_eq!(p["apps"], json!([]));
    }
    let both = format!("{ROW}\n{}", ROW.replace("Código, IDE", "Private"));
    assert_eq!(run(&s, request(&both)).await["recoverableSeconds"], 0);
}

#[tokio::test]
async fn activity_trace_undo_invalidates_query_without_touching_local_references() {
    use crate::mcp_server::{
        protocol,
        tools::{ActivityAccess, McpData},
    };
    let (_dir, s) = fixture().await;
    let p = run(&s, approve(&s, request(ROW)).await).await;
    let notes = sqlx_sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    crate::db::migrations::run_migrations(&notes).await.unwrap();
    let host = McpData {
        profile: "default".into(),
        memory_enabled: false,
        notes,
        now: now(),
        activity: ActivityAccess::Open {
            store: s.clone(),
            settings: Default::default(),
        },
    };
    for i in 0..301 {
        let a = start() + Duration::seconds(1200 + i * 2);
        query(
            "INSERT INTO timeline_sessions(
             app_name,started_at,ended_at,duration_ms,first_frame_id,
             last_frame_id,frame_count,status,category,confidence)
         VALUES('Editor',?,?,1000,0,0,1,'closed','coding',1)",
        )
        .bind(timestamp(a))
        .bind(timestamp(a + Duration::seconds(1)))
        .execute(s.pool())
        .await
        .unwrap();
    }
    let mut req = json!({
        "id": 1, "jsonrpc": "2.0", "method": "tools/call",
        "params": {"name": "get_activity_report", "arguments": {
            "view": "sessions", "from": timestamp(start()), "to": timestamp(now()), "timeZone": "UTC"
        }}
    });
    let response = protocol::handle(&host, &req).await.unwrap();
    let doc: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(doc["coverage"]["importedOnlyMs"], 300000);
    assert_eq!(doc["sources"]["trace"]["importedOnlyMs"], 300000);
    assert_eq!(doc["coverage"]["basicMs"], 600000);
    assert_eq!(doc["totals"]["foregroundMs"], 901000);
    assert_eq!(doc["totals"]["interactionMs"], 0);
    assert_eq!(doc["hasMore"], true);
    req["params"]["arguments"]["cursor"] = doc["nextCursor"].clone();
    let revision = s.data_revision().await.unwrap();
    run(&s, json!({"action":"undo","id":p["id"]})).await;
    assert_eq!(s.data_revision().await.unwrap(), revision);
    let stale = protocol::handle(&host, &req).await.unwrap();
    assert!(stale.to_string().contains("activity_cursor_invalid"));
    assert_eq!(coverage(&s).await, (600000, 0, 600000));
}

#[tokio::test]
async fn concurrent_confirmation_and_reopen_keep_one_minimized_batch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace.sqlite");
    let keys = MemoryKeyStore::default();
    let s = ActivityStore::open(&path, &keys).await.unwrap();
    local(&s, 0, 600).await;
    let confirm = approve(&s, request(ROW)).await;
    let (a, b) = tokio::join!(run(&s, confirm.clone()), run(&s, confirm));
    assert_eq!(
        a["addedSeconds"].as_i64().unwrap() + b["addedSeconds"].as_i64().unwrap(),
        300
    );
    s.close().await;
    let s = ActivityStore::open(&path, &keys).await.unwrap();
    assert_eq!(coverage(&s).await, (600000, 300000, 900000));
    assert_eq!(
        run(&s, json!({"action":"list"}))
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let row =
        query("SELECT source,device,identity,app FROM trace_batches JOIN trace_spans ON id=batch")
            .fetch_one(s.pool())
            .await
            .unwrap();
    assert_eq!(row.get::<&str, _>(0), "trace-0.2.1");
    for n in 1..4 {
        assert_eq!(row.get::<&str, _>(n).len(), 64);
    }
}

#[tokio::test]
async fn trace_retention_review_counts_spans_and_sweep_clips_expired_prefix() {
    use crate::activity::settings::Layer;
    let (_dir, s) = fixture().await;
    let current = ActivitySettings::default();
    let mut next = current.clone();
    let cutoff = start() + Duration::seconds(710);
    next.retention_floors.insert(Layer::Raw, cutoff);
    let before = s.retention_impact(&current, &next, now()).await.unwrap();
    run(&s, approve(&s, request(ROW)).await).await;
    let after = s.retention_impact(&current, &next, now()).await.unwrap();
    assert_eq!(after, before + 1);
    next.retention_floors.insert(Layer::Structured, cutoff);
    let count = s.retention_impact(&current, &next, now()).await.unwrap();
    assert_eq!(count, 2); // One local session and one imported span.
    s.sweep(now(), &next).await.unwrap();
    let span = query("SELECT start_ms,end_ms FROM trace_spans")
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert_eq!(span.get::<i64, _>(0), cutoff.timestamp_millis());
    assert_eq!(
        span.get::<i64, _>(1),
        (start() + Duration::seconds(900)).timestamp_millis()
    );
    let rows = call(&s, &next, json!({"action":"list"})).await.unwrap();
    assert_eq!(rows[0]["seconds"], 190);
}

#[tokio::test]
async fn trace_disabled_cannot_read_batch_history() {
    let (_dir, s) = fixture().await;
    run(&s, approve(&s, request(ROW)).await).await;
    let settings = ActivitySettings {
        enabled: false,
        ..Default::default()
    };
    assert!(call(&s, &settings, json!({"action":"list"})).await.is_err());
}
