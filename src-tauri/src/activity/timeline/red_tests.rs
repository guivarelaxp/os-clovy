//! Acceptance test for the timeline slice (WT-20261004 S3): app switch and a
//! gap without suspension evidence through the real ETL, store, and day statistics.

use chrono::{DateTime, Duration, TimeZone, Utc};

use super::builder::GapKind;
use super::etl::run_pass;
use super::timeline_view;
use crate::activity::key::MemoryKeyStore;
use crate::activity::settings::ActivitySettings;
use crate::activity::store::{ActivityStore, NewFrame, TextSource, ACTIVITY_DB_FILE};

fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 1, hour, minute, 0).unwrap()
}

async fn frames(
    store: &ActivityStore,
    start: DateTime<Utc>,
    count: i64,
    app: &str,
    title: &str,
    url: Option<&str>,
) {
    for index in 0..count {
        store
            .insert_frame(&NewFrame {
                captured_at: start + Duration::seconds(index * 2),
                app_name: app.into(),
                bundle_id: None,
                window_title: Some(title.into()),
                browser_url: url.map(str::to_string),
                text_source: TextSource::Accessibility,
                text: Some(format!("{title} {index}")),
                input_idle_ms: None,
            })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn activity_timeline_switch_and_unknown_gap_are_excluded_from_session_time() {
    let dir = tempfile::tempdir().unwrap();
    let store = ActivityStore::open(
        &dir.path().join(ACTIVITY_DB_FILE),
        &MemoryKeyStore::default(),
    )
    .await
    .unwrap();
    // Editor 10 min, browser 5 min, no observations 9:15 to 10:30, editor again.
    frames(
        &store,
        at(9, 0),
        300,
        "Code",
        "main.rs \u{2014} os-clovy",
        None,
    )
    .await;
    frames(
        &store,
        at(9, 10),
        150,
        "Google Chrome",
        "Docs",
        Some("https://docs.rs/x"),
    )
    .await;
    frames(
        &store,
        at(10, 30),
        30,
        "Code",
        "main.rs \u{2014} os-clovy",
        None,
    )
    .await;
    run_pass(&store, at(10, 31), &[]).await.unwrap();

    let settings = ActivitySettings {
        enabled: true,
        ..ActivitySettings::default()
    };
    let view = timeline_view(&store, &settings, at(0, 0), at(23, 59), at(10, 31))
        .await
        .unwrap();
    let sessions: Vec<(&str, i64, bool)> = view
        .sessions
        .iter()
        .map(|session| {
            (
                session.app_name.as_str(),
                session.duration_ms / 1000,
                session.active,
            )
        })
        .collect();
    assert_eq!(
        sessions,
        vec![
            ("Code", 600, false),
            ("Google Chrome", 300, false),
            ("Code", 60, true)
        ]
    );
    assert_eq!(view.gaps.len(), 1);
    assert_eq!(view.gaps[0].kind, GapKind::Unknown);
    assert_eq!(view.gaps[0].duration_ms, 75 * 60_000);
    assert_eq!(view.stats.focused_ms, 16 * 60_000);
    assert_eq!(view.stats.away_ms, 0);
    let by_category: i64 = view
        .stats
        .categories
        .iter()
        .map(|entry| entry.duration_ms)
        .sum();
    assert_eq!(by_category, view.stats.focused_ms);
}

use crate::activity::store::timestamp;
use serde_json::{json, Value};
use sqlx::query::query;

fn instant(ms: i64) -> DateTime<Utc> {
    at(9, 0) + Duration::milliseconds(ms)
}
fn ms(n: i64) -> i64 {
    instant(n).timestamp_millis()
}

async fn observed(
    store: &ActivityStore,
    app: &str,
    start: i64,
    end: i64,
    title: &str,
    url: Option<&str>,
) -> i64 {
    let id = store
        .insert_frame(&NewFrame {
            captured_at: instant(start),
            app_name: app.into(),
            bundle_id: None,
            window_title: Some(title.into()),
            browser_url: url.map(str::to_string),
            text_source: TextSource::None,
            text: None,
            input_idle_ms: Some(0),
        })
        .await
        .unwrap();
    let row=query("INSERT INTO timeline_sessions(app_name,started_at,ended_at,duration_ms,first_frame_id,last_frame_id,frame_count,status,category) VALUES (?,?,?,?,?,?,1,'closed','idle_personal')")
        .bind(app).bind(timestamp(instant(start))).bind(timestamp(instant(end))).bind(end-start).bind(id).bind(id).execute(store.pool()).await.unwrap().last_insert_rowid();
    query("INSERT INTO timeline_session_windows VALUES(?,?,?,?,?,1)")
        .bind(row)
        .bind(title)
        .bind(url.unwrap_or_default())
        .bind(timestamp(instant(start)))
        .bind(timestamp(instant(end)))
        .execute(store.pool())
        .await
        .unwrap();
    row
}
async fn report(store: &ActivityStore, settings: &ActivitySettings, now: i64) -> Value {
    let view = timeline_view(store, settings, instant(0), instant(now), instant(now))
        .await
        .unwrap();
    json!(view.report)
}
async fn open(dir: &tempfile::TempDir, keys: &MemoryKeyStore) -> ActivityStore {
    ActivityStore::open(&dir.path().join(ACTIVITY_DB_FILE), keys)
        .await
        .unwrap()
}
#[tokio::test]
async fn objectives_do_not_disclose_document_paths_or_infer_a_root_from_a_title() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let mut settings = ActivitySettings::default();
    settings.capture_fields.document = true;
    observed(&store, "Code", 0, 10000, "lib.rs - twin", None).await;
    query("INSERT INTO frame_documents VALUES(1,'/private/fixture/twin/lib.rs',NULL)")
        .execute(store.pool())
        .await
        .unwrap();
    let value = report(&store, &settings, 10000).await;
    assert_eq!(value["documents"]["1"], "lib.rs");
    assert_eq!(
        value["objectives"]["pieces"][0]["attribution"]["confidence"],
        "estimated"
    );
    assert!(!value.to_string().contains("/private/"));
}
#[tokio::test]
async fn objectives_title_alone_never_confirms_agent_time_or_distraction() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    observed(&store, "Zeron", 0, 10000, "Running demo", None).await;
    observed(&store, "Aside", 10000, 20000, "Running demo", None).await;
    let value = report(&store, &ActivitySettings::default(), 20000).await;
    assert!(value["agentMs"].is_null());
    assert_eq!(value["objectives"]["appSwitches"], 1);
    assert_eq!(value["objectives"]["objectiveSwitches"], 0);
    assert_eq!(value["objectives"]["blocks"], json!([]));
    assert_eq!(
        value["objectives"]["pieces"][0]["attribution"]["confidence"],
        "unknown"
    );
    for name in ["zeron", "aside", "telegram"] {
        assert!(value["objectives"]["unavailable"]
            .as_array()
            .unwrap()
            .contains(&json!(name)));
    }
}
#[tokio::test]
async fn objectives_clean_legacy_urls_on_detail_reads_and_honor_field_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let id = observed(
        &store,
        "Aside",
        0,
        10000,
        "Demo",
        Some("https://name:example@demo.invalid/run?test=1#tab"),
    )
    .await;
    let mut settings = ActivitySettings::default();
    let read = |settings: ActivitySettings| {
        let db = &store;
        async move {
            super::visible_session_detail(db, &settings, id, instant(10000))
                .await
                .unwrap()
                .unwrap()
        }
    };
    assert_eq!(
        read(settings.clone()).await.windows[0]
            .browser_url
            .as_deref(),
        Some("https://demo.invalid/run")
    );
    settings.capture_fields.url = false;
    assert!(read(settings).await.windows[0].browser_url.is_none());
}

async fn command(
    store: &ActivityStore,
    settings: &ActivitySettings,
    now: i64,
    input: Value,
) -> Result<Value, String> {
    crate::activity::rules::execute(
        store,
        settings,
        instant(now),
        serde_json::from_value(input).unwrap(),
        || true,
    )
    .await
    .map(|result| json!(result))
    .map_err(|e| e.to_string())
}
async fn save(
    store: &ActivityStore,
    settings: &ActivitySettings,
    now: i64,
    rev: i64,
    edit: Value,
) -> Value {
    let mut req = json!({"action":"preview","revision":rev,"edit":edit});
    let preview = command(store, settings, now, req.clone()).await.unwrap();
    req["action"] = json!("apply");
    req["token"] = preview["token"].clone();
    command(store, settings, now, req).await.unwrap();
    preview
}
fn correction(a: i64, b: i64, name: &str) -> Value {
    json!({"kind":"correction","fromMs":ms(a),"toMs":ms(b),"objective":name,"tags":["Work","Demo","Work"]})
}
fn rule(a: i64, b: i64, field: &str, pattern: &str) -> Value {
    let mut r = correction(a, b, "Launch");
    r["kind"] = json!("rule");
    r["field"] = json!(field);
    r["pattern"] = json!(pattern);
    r["priority"] = json!(5);
    r
}
#[tokio::test]
async fn objectives_three_records_one_protected_atomic_inverse_and_reauthorization() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let mut settings = ActivitySettings::default();
    for i in 0..3 {
        observed(&store, "Zeron", i * 60000, (i + 1) * 60000, "Review", None).await;
    }
    query("INSERT INTO day_summaries VALUES('2026-10-01','old','unchanged','[]','[]',1,'en','mock','manual','old')").execute(store.pool()).await.unwrap();
    save(
        &store,
        &settings,
        180000,
        0,
        correction(60000, 120000, "Manual"),
    )
    .await;
    let req = json!({"action":"preview","revision":1,"edit":rule(0,180000,"app","Zeron")});
    let preview = command(&store, &settings, 180000, req.clone())
        .await
        .unwrap();
    assert_eq!(preview["records"], json!([1, 2, 3]));
    assert_eq!(preview["conflicts"], json!([2]));
    assert_eq!(preview["changed"], json!([1, 3]));
    assert_eq!(preview["deltaMs"], 120000);
    let before = report(&store, &settings, 180000).await;
    assert!(before["objectives"]["pieces"][0]["attribution"]["objective"].is_null());
    let mut apply = req;
    apply["action"] = json!("apply");
    apply["token"] = preview["token"].clone();
    let mut revoked = settings.clone();
    revoked.ignored_apps.push("Zeron".into());
    assert!(command(&store, &revoked, 180000, apply.clone())
        .await
        .is_err());
    command(&store, &settings, 180000, apply.clone())
        .await
        .unwrap();
    assert!(command(&store, &settings, 180000, apply).await.is_err());
    let after = report(&store, &settings, 180000).await;
    let o = &after["objectives"];
    assert_eq!(o["stale"], true);
    assert_eq!(o["pieces"][1]["attribution"]["objective"], "Manual");
    assert_eq!(
        o["pieces"][0]["attribution"]["tags"],
        json!(["Work", "Demo"])
    );
    assert_eq!(o["pieces"][2]["attribution"]["objective"], "Launch");
    assert_eq!(o["attributedMs"], 180000);
    assert_eq!(after["foregroundMs"], 180000);
    assert_eq!(after, report(&store, &settings, 180000).await);
    command(
        &store,
        &settings,
        180000,
        json!({"action":"undo","revision":2}),
    )
    .await
    .unwrap();
    let undone = report(&store, &settings, 180000).await;
    assert_eq!(
        undone["objectives"]["pieces"],
        before["objectives"]["pieces"]
    );
    assert_eq!(undone["objectives"]["revision"], 3);
    println!(
        "OBJECTIVE_FIXTURE {}",
        json!({"before":before,"preview":preview,"after":after,"undone":undone,"edit":rule(0,180000,"app","Zeron")})
    );
    settings.ignored_apps.push("Zeron".into());
    command(
        &store,
        &settings,
        180000,
        json!({"action":"undo","revision":3}),
    )
    .await
    .unwrap();
    assert!(!report(&store, &settings, 180000)
        .await
        .to_string()
        .contains("Manual"));
    let narrative: String = sqlx::query_scalar::query_scalar("SELECT narrative FROM day_summaries")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(narrative, "unchanged");
}
#[tokio::test]
async fn objectives_block_switches_boundary_and_confirmed_competitor() {
    for (delay, expected) in [(45000, 1), (119000, 1), (120000, 2), (301000, 2)] {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir, &MemoryKeyStore::default()).await;
        let settings = ActivitySettings::default();
        let end = 180000 + delay;
        observed(&store, "Zeron", 0, 60000, "Demo", None).await;
        observed(&store, "Aside", 60000, 120000, "Demo", None).await;
        if delay <= 120000 {
            observed(&store, "Personal", 120000, 120000 + delay, "", None).await;
        }
        observed(&store, "Zeron", 120000 + delay, end, "Demo", None).await;
        save(&store, &settings, end, 0, rule(0, end, "title", "Demo")).await;
        let r = report(&store, &settings, end).await;
        let o = &r["objectives"];
        assert_eq!(o["blocks"].as_array().unwrap().len(), expected);
        assert_eq!(o["attributedMs"], 180000);
        assert_eq!(o["objectiveSwitches"], 0);
        if expected == 1 {
            assert_eq!(o["blocks"][0]["durationMs"], 180000);
            assert_eq!(o["blocks"][0]["interruptionMs"], delay);
            assert_eq!(o["appSwitches"], 3);
            save(
                &store,
                &settings,
                end,
                1,
                correction(120000, 120000 + delay, "Other"),
            )
            .await;
            let changed = report(&store, &settings, end).await;
            assert_eq!(changed["objectives"]["objectiveSwitches"], 2);
            assert_eq!(changed["objectives"]["blocks"].as_array().unwrap().len(), 3);
        }
    }
}
#[tokio::test]
async fn objectives_split_merge_overlap_and_future_rules() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let settings = ActivitySettings::default();
    observed(&store, "Code", 0, 60000, "Demo", None).await;
    observed(&store, "Code", 50000, 120000, "Demo", None).await;
    let mut future = rule(0, 60000, "title", "Demo");
    future["future"] = json!(true);
    assert_eq!(
        save(&store, &settings, 60000, 0, future).await["changed"],
        json!([])
    );
    assert_eq!(
        report(&store, &settings, 120000).await["objectives"]["attributedMs"],
        60000
    );
    save(
        &store,
        &settings,
        120000,
        1,
        correction(15000, 120000, "Work"),
    )
    .await;
    save(
        &store,
        &settings,
        120000,
        2,
        json!({"kind":"split","fromMs":ms(15000),"toMs":ms(120000),"splitMs":ms(30000)}),
    )
    .await;
    let first = report(&store, &settings, 120000).await;
    assert_eq!(first["objectives"]["blocks"][0]["durationMs"], 15000);
    let mut merge = correction(15000, 120000, "Work");
    merge["kind"] = json!("merge");
    save(&store, &settings, 120000, 3, merge).await;
    let next = report(&store, &settings, 120000).await;
    assert_eq!(next["objectives"]["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(next["objectives"]["attributedMs"], 105000);
    assert_eq!(next["foregroundMs"], 120000);
}
async fn interruption(store: &ActivityStore, reason: &str, start: i64, end: i64) {
    query("INSERT INTO capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms) VALUES(?,?,'local',?,NULL,0,0,?)").bind(ms(start)).bind(ms(end)).bind(reason).bind(ms(start)).execute(store.pool()).await.unwrap();
    query("INSERT INTO capture_intervals(start_ms,end_ms,source,reason,level,content,reduced,clock_ms) VALUES(?,?,'local','active','basic',0,0,?)").bind(ms(end)).bind(ms(end+1)).bind(ms(end)).execute(store.pool()).await.unwrap();
}
#[tokio::test]
async fn objectives_overnight_restart_pause_privacy_reminder_and_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let settings = ActivitySettings::default();
    let store = open(&dir, &keys).await;
    command(&store,&settings,0,json!({"action":"start","revision":0,"label":"Launch","absentMinutes":120,"sleepMinutes":30})).await.unwrap();
    let wake = 86400000;
    observed(&store, "Code", 0, wake + 120000, "Demo", None).await;
    interruption(&store, "manual", 20000, 30000).await;
    interruption(&store, "excluded", 30000, 40000).await;
    interruption(&store, "sleep", 60000, wake).await;
    assert_eq!(
        report(&store, &settings, 960000).await["objectives"]["intent"]["reminder"],
        true
    );
    store.close().await;
    let store = open(&dir, &keys).await;
    let morning = report(&store, &settings, wake + 60000).await;
    let o = &morning["objectives"];
    assert_eq!(o["intent"]["endedAt"], ms(60000));
    assert_eq!(o["intent"]["reason"], "sleep");
    assert_eq!(o["attributedMs"], 40000);
    command(
        &store,
        &settings,
        wake + 60000,
        json!({"action":"recover","revision":o["revision"]}),
    )
    .await
    .unwrap();
    let recovered = report(&store, &settings, wake + 60000).await;
    assert_eq!(recovered["objectives"]["attributedMs"], 100000);
    command(
        &store,
        &settings,
        wake + 60000,
        json!({"action":"end","revision":recovered["objectives"]["revision"]}),
    )
    .await
    .unwrap();
    let stopped = report(&store, &settings, wake + 120000).await;
    assert_eq!(stopped["objectives"]["attributedMs"], 100000);
    command(&store,&settings,wake+60000,json!({"action":"start","label":"Next","minutes":1,"revision":stopped["objectives"]["revision"]})).await.unwrap();
    assert_eq!(
        report(&store, &settings, wake + 180000).await["objectives"]["intent"]["endedAt"],
        ms(wake + 120000)
    );
}

#[tokio::test]
async fn objectives_url_rule_drops_legacy_parameters_and_ignored_context_without_a_domain() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let mut settings = ActivitySettings::default();
    observed(
        &store,
        "Aside",
        0,
        60000,
        "Review",
        Some("https://demo.invalid/run?private=1"),
    )
    .await;
    save(
        &store,
        &settings,
        60000,
        0,
        rule(0, 60000, "url", "https://demo.invalid/run?q=test#demo"),
    )
    .await;
    assert_eq!(
        report(&store, &settings, 60000).await["objectives"]["attributedMs"],
        60000
    );
    let saved: String =
        sqlx::query_scalar::query_scalar("SELECT edit FROM activity_revisions WHERE action='edit'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(!saved.contains("?q"));
    settings.ignored_domains.push("demo.invalid".into());
    let hidden = report(&store, &settings, 60000).await;
    assert_eq!(hidden["objectives"]["pieces"], json!([]));
    assert_eq!(hidden["foregroundMs"], 0);
}
#[tokio::test]
async fn objectives_path_and_coding_source_require_current_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let mut settings = ActivitySettings::default();
    settings.capture_fields.document = true;
    let base = dir.path().canonicalize().unwrap();
    query("INSERT INTO activity_folders(path) VALUES(?)")
        .bind(base.to_str())
        .execute(store.pool())
        .await
        .unwrap();
    for (i, name) in ["a", "b"].iter().enumerate() {
        let root = base.join(name).join("twin");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let path = root.join("demo.rs");
        std::fs::write(&path, "").unwrap();
        let id = observed(
            &store,
            "Code",
            i as i64 * 60000,
            (i as i64 + 1) * 60000,
            path.to_str().unwrap(),
            None,
        )
        .await;
        query("INSERT INTO frame_documents VALUES(?,?,NULL)")
            .bind(id)
            .bind(path.to_str())
            .execute(store.pool())
            .await
            .unwrap();
    }
    let root = base.join("a/twin");
    query("INSERT INTO coding_agent_blocks(source,session_id,started_at,ended_at,cwd,transcript,state,updated_at) VALUES('codex','synthetic',?,?,?,'not visible','live','demo')")
 .bind(timestamp(instant(0))).bind(timestamp(instant(60000))).bind(root.to_str()).execute(store.pool()).await.unwrap();
    settings.coding_agents.codex = true;
    let linked = report(&store, &settings, 120000).await;
    let o = &linked["objectives"];
    assert_eq!(o["pieces"][0]["attribution"]["origin"], "link");
    assert_eq!(o["pieces"][1]["attribution"]["origin"], "root");
    assert_ne!(o["blocks"][0]["objective"], o["blocks"][1]["objective"]);
    assert!(!o.to_string().contains(base.to_str().unwrap()));
    assert!(linked["agentMs"].is_null());
    settings.coding_agents.codex = false;
    let view = timeline_view(
        &store,
        &settings,
        instant(0),
        instant(120000),
        instant(120000),
    )
    .await
    .unwrap();
    assert_eq!(
        json!(view.report)["objectives"]["pieces"][0]["attribution"]["origin"],
        "root"
    );
    assert!(!json!(view.sessions)
        .to_string()
        .contains(base.to_str().unwrap()));
    let saved = save(
        &store,
        &settings,
        120000,
        0,
        rule(0, 120000, "path", root.to_str().unwrap()),
    )
    .await;
    assert_eq!(saved["records"], json!([1]));
    settings.capture_fields.document = false;
    assert!(!report(&store, &settings, 120000)
        .await
        .to_string()
        .contains("Launch"));
}
#[tokio::test]
async fn objectives_invalidation_failure_rolls_back_edit_and_leaves_revision_reusable() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let settings = ActivitySettings::default();
    observed(&store, "Aside", 0, 60000, "Review", None).await;
    query("INSERT INTO day_hour_reports VALUES('h','2026-10-01',?,?,1,'unchanged','[]','','{}','en','mock','old',NULL)").bind(timestamp(instant(0))).bind(timestamp(instant(60000))).execute(store.pool()).await.unwrap();
    query("CREATE TRIGGER abort_change BEFORE INSERT ON activity_stale BEGIN SELECT RAISE(ABORT,'synthetic'); END").execute(store.pool()).await.unwrap();
    let mut req = json!({"action":"preview","revision":0,"edit":correction(0,60000,"Launch")});
    req["token"] = command(&store, &settings, 60000, req.clone())
        .await
        .unwrap()["token"]
        .clone();
    req["action"] = json!("apply");
    assert!(command(&store, &settings, 60000, req.clone())
        .await
        .is_err());
    assert_eq!(
        report(&store, &settings, 60000).await["objectives"]["revision"],
        0
    );
    query("DROP TRIGGER abort_change")
        .execute(store.pool())
        .await
        .unwrap();
    command(&store, &settings, 60000, req).await.unwrap();
    assert_eq!(
        report(&store, &settings, 60000).await["objectives"]["stale"],
        true
    );
    query("UPDATE day_hour_reports SET generated_at='new'")
        .execute(store.pool())
        .await
        .unwrap();
    assert_eq!(
        report(&store, &settings, 60000).await["objectives"]["stale"],
        false
    );
}
#[tokio::test]
async fn objectives_absence_is_opt_in_and_cannot_bypass_a_manual_correction() {
    for opt_in in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir, &MemoryKeyStore::default()).await;
        let settings = ActivitySettings::default();
        let mut start = json!({"action":"start","revision":0,"label":"Tag"});
        if opt_in {
            start["absentMinutes"] = json!(10);
        }
        command(&store, &settings, 0, start).await.unwrap();
        observed(&store, "Code", 0, 900000, "Review", None).await;
        interruption(&store, "locked", 60000, 840000).await;
        save(&store, &settings, 50000, 1, correction(0, 30000, "Manual")).await;
        let v = report(&store, &settings, 900000).await;
        assert_eq!(v["foregroundMs"], 120000);
        assert_eq!(
            v["objectives"]["attributedMs"],
            if opt_in { 60000 } else { 120000 }
        );
        assert_eq!(
            v["objectives"]["pieces"][0]["attribution"]["objective"],
            "Manual"
        );
        assert_eq!(
            v["objectives"]["intent"]["reason"],
            if opt_in {
                json!("absence")
            } else {
                Value::Null
            }
        );
    }
}

#[tokio::test]
async fn objectives_short_weak_estimate_is_a_detour_not_a_confirmed_switch() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let settings = ActivitySettings::default();
    observed(&store, "Zeron", 0, 60000, "Delivery", None).await;
    observed(&store, "Code", 60000, 105000, "file - spare", None).await;
    observed(&store, "Aside", 105000, 165000, "Delivery", None).await;
    save(
        &store,
        &settings,
        165000,
        0,
        rule(0, 165000, "title", "Delivery"),
    )
    .await;
    let r = report(&store, &settings, 165000).await;
    assert_eq!(r["objectives"]["blocks"][0]["durationMs"], 120000);
    assert_eq!(r["objectives"]["objectiveSwitches"], 0);
    assert_eq!(
        r["objectives"]["pieces"][1]["attribution"]["confidence"],
        "estimated"
    );
}

#[tokio::test]
async fn objectives_preview_honors_older_intents_and_equal_priority_pending() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let settings = ActivitySettings::default();
    observed(&store, "Code", 0, 60000, "Build", None).await;
    observed(&store, "Code", 60000, 120000, "Review", None).await;
    command(
        &store,
        &settings,
        0,
        json!({"action":"start","revision":0,"label":"First"}),
    )
    .await
    .unwrap();
    command(
        &store,
        &settings,
        60000,
        json!({"action":"end","revision":1}),
    )
    .await
    .unwrap();
    command(
        &store,
        &settings,
        120000,
        json!({"action":"start","revision":2,"label":"Next"}),
    )
    .await
    .unwrap();
    let p = save(&store, &settings, 130000, 3, rule(0, 120000, "app", "Code")).await;
    assert_eq!(p["conflicts"], json!([1]));
    assert_eq!(p["changed"], json!([2]));
    assert_eq!(p["deltaMs"], 60000);
    let mut competing = rule(0, 120000, "title", "Review");
    competing["objective"] = json!("Other");
    let p = save(&store, &settings, 130000, 4, competing).await;
    assert_eq!(p["conflicts"], json!([2]));
    let o = &report(&store, &settings, 130000).await["objectives"];
    assert_eq!(o["pieces"][1]["attribution"]["pending"], true);
    assert_eq!(o["attributedMs"], 60000);
}

#[tokio::test]
async fn objectives_expired_evidence_cannot_trigger_a_rule_on_a_surviving_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir, &MemoryKeyStore::default()).await;
    let settings = ActivitySettings {
        retention_days: 1,
        ..Default::default()
    };
    observed(&store, "Demo", 0, 120000, "Expired", None).await;
    let request =
        json!({"action":"preview","revision":0,"edit":rule(60000,120000,"title","Expired")});
    assert!(command(&store, &settings, 86460000, request).await.is_err());
}

#[tokio::test]
async fn retention_stage5_second_month_keeps_only_totals_after_source_expires() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let path = dir.path().join(ACTIVITY_DB_FILE);
    let store = ActivityStore::open(&path, &keys).await.unwrap();
    frames(
        &store,
        at(9, 0),
        30,
        "PrivateApp",
        "SecretQuasar",
        Some("https://private.invalid/path"),
    )
    .await;
    run_pass(&store, at(10, 0), &[]).await.unwrap();
    let settings: ActivitySettings = serde_json::from_value(
        serde_json::json!({"retentionDays":30,"structuredRetention":"months12"}),
    )
    .unwrap();
    let now = at(10, 0) + Duration::days(65);
    let view = timeline_view(&store, &settings, at(9, 0), at(10, 0), now)
        .await
        .unwrap();
    assert_eq!(view.report.foreground_ms, 60_000);
    assert!(view.sessions.is_empty());
    let report = serde_json::to_value(&view.report).unwrap();
    assert_eq!(report["originExpired"], true);
    for secret in ["PrivateApp", "SecretQuasar", "private.invalid"] {
        assert!(!report.to_string().contains(secret));
    }
    assert!(
        super::search_view(&store, &settings, "SecretQuasar", None, None, 10, now)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn retention_stage5_compaction_keeps_minimized_spans_and_discards_recoverable_material() {
    use crate::activity::store::TIMELINE_CONSUMER;
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let store = open(&dir, &keys).await;
    frames(
        &store,
        at(9, 0),
        30,
        "PrivateApp",
        "SecretQuasar",
        Some("https://private.invalid/path"),
    )
    .await;
    run_pass(&store, at(10, 0), &[]).await.unwrap();
    let cursor = store.processing_cursor(TIMELINE_CONSUMER).await.unwrap();
    let settings:ActivitySettings=serde_json::from_value(json!({"retentionDays":30,"structuredRetention":"months12","dailyRetention":"months24","monthlyRetention":"untilDeleted"})).unwrap();
    save(
        &store,
        &settings,
        3_600_000,
        0,
        correction(0, 60_000, "SecretQuasar"),
    )
    .await;
    let now = at(10, 0) + Duration::days(65);
    let before = super::agent_tools::dispatch(
        &store,
        &settings,
        "get_activity_timeline",
        &json!({"from":at(9,0),"to":at(10,0)}),
        now,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(before["stats"]["focusedMinutes"], 1.0);
    assert_eq!(before["originExpired"], true);
    assert_eq!(before["sessions"], json!([]));
    for _ in 0..2 {
        store.sweep(now, &settings).await.unwrap();
    }
    store.close().await;
    let store = open(&dir, &keys).await;
    assert_eq!(
        store.processing_cursor(TIMELINE_CONSUMER).await.unwrap(),
        cursor
    );
    for sql in [
        "SELECT count(*) FROM timeline_search",
        "SELECT count(*) FROM timeline_session_windows",
        "SELECT count(*) FROM frame_texts",
        "SELECT count(*) FROM activity_revisions WHERE edit IS NOT NULL",
        "SELECT count(*) FROM timeline_sessions",
        "SELECT count(*) FROM timeline_state WHERE state_json LIKE '%SecretQuasar%'",
    ] {
        let count: i64 = sqlx::query_scalar::query_scalar(sql)
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(count, 0, "{sql}");
    }
    let after = super::agent_tools::dispatch(
        &store,
        &settings,
        "get_activity_timeline",
        &json!({"from":at(9,0),"to":at(10,0)}),
        now,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(before, after);
    assert!(super::visible_session_detail(&store, &settings, 1, now)
        .await
        .unwrap()
        .is_none());
    assert!(command(
        &store,
        &settings,
        65 * 86400000,
        json!({"action":"undo","revision":1})
    )
    .await
    .is_err());
}

#[tokio::test]
async fn retention_stage5_erasure_invalidates_preview_and_undo_before_recalculation() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let store = open(&dir, &keys).await;
    let s = ActivitySettings::default();
    frames(&store, at(9, 0), 30, "PrivateApp", "SecretQuasar", None).await;
    frames(&store, at(9, 1), 30, "Public", "Allowed", None).await;
    run_pass(&store, at(10, 0), &[]).await.unwrap();
    save(
        &store,
        &s,
        3_600_000,
        0,
        correction(0, 60_000, "SecretQuasar"),
    )
    .await;
    let mut old = json!({"action":"preview","revision":1,"edit":correction(0,60_000,"Private")});
    let review = command(&store, &s, 3_600_000, old.clone()).await.unwrap();
    old["action"] = json!("apply");
    old["token"] = review["token"].clone();
    let erase = json!({"action":"erase","revision":1,"fromMs":ms(0),"toMs":ms(60_000)});
    command(&store, &s, 3_600_000, erase).await.unwrap();
    assert!(command(&store, &s, 3_600_000, old).await.is_err());
    assert!(
        command(&store, &s, 3_600_000, json!({"action":"undo","revision":2}))
            .await
            .is_err()
    );
    store.close().await;
    let store = open(&dir, &keys).await;
    for restart in [false, true] {
        let view = timeline_view(&store, &s, at(9, 0), at(10, 0), at(10, 0))
            .await
            .unwrap();
        assert_eq!(view.report.foreground_ms, 60_000);
        assert_eq!(view.sessions.len(), 1);
        assert!(!json!(view.report).to_string().contains("SecretQuasar"));
        assert!(
            super::search_view(&store, &s, "SecretQuasar", None, None, 10, at(10, 0))
                .await
                .unwrap()
                .is_empty()
        );
        assert!(super::visible_session_detail(&store, &s, 1, at(10, 0))
            .await
            .unwrap()
            .is_none());
        if !restart {
            run_pass(&store, at(10, 0), &[]).await.unwrap();
        }
    }
}

#[tokio::test]
async fn retention_stage5_layered_totals_and_profile_memory_are_independent_after_upgrade() {
    use crate::activity::settings::Layer;
    use crate::activity::sources::Scope;
    use crate::day_intelligence::history::{Certainty, Window};
    use sqlx::query::query;
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let store = open(&dir, &keys).await;
    let from = at(9, 0);
    let to = at(10, 0);
    frames(&store, from, 30, "SecretApp", "SecretQuasar", None).await;
    run_pass(&store, to, &[]).await.unwrap();
    // An activity v10 database already has an ETL cursor and indexed rows.
    for table in [
        "fact_dependencies",
        "project_facts",
        "activity_identity",
        "retained_spans",
        "activity_removals",
    ] {
        query(&format!("DROP TABLE {table}"))
            .execute(store.pool())
            .await
            .unwrap();
    }
    query("DELETE FROM schema_migrations WHERE version>10")
        .execute(store.pool())
        .await
        .unwrap();
    store.close().await;
    let store = open(&dir, &keys).await;
    let settings:ActivitySettings=serde_json::from_value(json!({"retentionDays":30,"structuredRetention":"months12","dailyRetention":"months24","monthlyRetention":"untilDeleted","projectRetention":"untilDeleted"})).unwrap();
    let shorter = settings.transition(
        ActivitySettings {
            retention_days: 7,
            ..settings.clone()
        },
        to + Duration::days(10),
    );
    assert_eq!(
        store
            .retention_impact(&settings, &shorter, to + Duration::days(10))
            .await
            .unwrap(),
        30
    );
    assert_eq!(
        timeline_view(&store, &settings, from, to, to + Duration::days(10))
            .await
            .unwrap()
            .sessions
            .len(),
        1
    );
    assert!(
        timeline_view(&store, &shorter, from, to, to + Duration::days(10))
            .await
            .unwrap()
            .sessions
            .is_empty()
    );
    save(
        &store,
        &settings,
        3_600_000,
        0,
        correction(0, 60_000, "SecretQuasar"),
    )
    .await;
    let report = timeline_view(&store, &settings, from, to, to)
        .await
        .unwrap()
        .report;
    let scope = Scope::new("alice");
    let live = Window {
        store: &store,
        settings: &settings,
        scope: &scope,
        from,
        to,
        now: to,
    }
    .read(&report)
    .await
    .unwrap();
    assert_eq!(live[0].name.as_deref(), Some("SecretQuasar"));
    assert_eq!(live[0].facts[0].certainty, Certainty::Confirmed);
    let now = to + Duration::days(390);
    store.sweep(now, &settings).await.unwrap();
    store.close().await;
    let store = open(&dir, &keys).await;
    let expired = timeline_view(&store, &settings, from, to, now)
        .await
        .unwrap()
        .report;
    assert_eq!(expired.foreground_ms, 0);
    for (layer, days, expected) in [
        (Layer::Daily, 390, 60_000),
        (Layer::Daily, 800, 0),
        (Layer::Monthly, 800, 60_000),
    ] {
        let summary = super::summary_view(
            &store,
            &settings,
            from,
            to,
            to + Duration::days(days),
            layer,
        )
        .await
        .unwrap();
        assert_eq!(summary.report.foreground_ms, expected);
        assert_eq!(summary.report.origin_expired, expected > 0);
        assert!(!json!(summary.report).to_string().contains("Secret"));
    }
    let stale = Window {
        store: &store,
        settings: &settings,
        scope: &scope,
        from,
        to,
        now,
    }
    .read(&expired)
    .await
    .unwrap();
    assert_eq!(stale[0].project, live[0].project);
    assert!(stale[0].facts[0].origin_expired);
    assert!(!json!(stale).to_string().contains("Secret"));
    assert!(Window {
        store: &store,
        settings: &settings,
        scope: &Scope::new("bob"),
        from,
        to,
        now
    }
    .read(&expired)
    .await
    .unwrap()
    .is_empty());
    command(
        &store,
        &settings,
        (now - from).num_milliseconds(),
        json!({"action":"erase","revision":1,"fromMs":ms(0),"toMs":ms(60_000)}),
    )
    .await
    .unwrap();
    assert!(Window {
        store: &store,
        settings: &settings,
        scope: &scope,
        from,
        to,
        now
    }
    .read(&expired)
    .await
    .is_err());
    let reduced = super::summary_view(&store, &settings, from, to, now, Layer::Monthly)
        .await
        .unwrap();
    assert_eq!(reduced.report.foreground_ms, 0);
    assert!(Window {
        store: &store,
        settings: &settings,
        scope: &scope,
        from,
        to,
        now
    }
    .read(&reduced.report)
    .await
    .unwrap()
    .is_empty());
}
