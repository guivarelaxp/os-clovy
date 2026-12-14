use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activity_stage8_verified_execution_is_separate_from_human_time() {
    let host = Host::start().await;
    let client = Client::open(&host.dir);
    let mut data = host.data.write().await;
    crate::mcp_server::tests::link_test_source(&mut data);
    drop(data);
    let args = month_range();
    let (productivity, _) = client.call("get_agent_productivity", &args).await;
    let (report, _) = client.call("get_activity_report", &args).await;
    for (app, expected) in [("Code", json!(300)), ("Docs", Value::Null)] {
        let mut filtered = month_range();
        filtered["app"] = json!(app);
        let (selected, _) = client.call(REPORT, &filtered).await;
        assert_eq!(selected["totals"]["agentMs"], expected);
        assert_eq!(selected["totals"]["estimatedFocusMs"], 0);
    }
    client.close().await;
    host.listener.stop_and_wait().await;
    // Three closed runs of 100 ms within the second session. Waiting,
    // approval and reopening do not imply execution or human interaction.
    assert_eq!(productivity["agents"][0]["executionMs"], 300);
    assert_eq!(report["totals"]["foregroundMs"], 2_198_000);
    assert_eq!(report["totals"]["interactionMs"], 0);
    assert_eq!(report["totals"]["agentMs"], 300);
}

use crate::activity::{
    exchange, rules,
    settings::ActivitySettings,
    store::{timestamp, ActivityStore},
    timeline,
};
use crate::day_intelligence::{
    pipeline::ReportContext, schedule::FixedZone, sources, trends::Period,
};
use chrono::{DateTime, Duration as Span, Utc};
use std::path::Path;

const REPORT: &str = "get_activity_report";

fn start() -> DateTime<Utc> {
    "2026-09-01T00:00:00Z".parse().unwrap()
}

fn trace_request() -> Value {
    json!({
        "action":"preview", "from":"2026-09-07T12:00","to":"2026-09-07T12:30",
        "device":"Synthetic","timeZone":"UTC",
        "csv":concat!(
            "start,end,seconds,app,bundle_id,title,path,url,tags\n",
            "2026-09-07T12:02:00Z,2026-09-07T12:07:00Z,300,Editor,dev.editor,Review,,,\n",
            "2026-09-07T12:10:00Z,2026-09-07T12:15:00Z,300,ForbiddenCSV,dev.hidden,Incognito,,,\n"
        )
    })
}

async fn trace(
    store: &ActivityStore,
    settings: &ActivitySettings,
    now: DateTime<Utc>,
    request: Value,
) -> Result<Value, crate::activity::store::StoreError> {
    exchange::execute(
        store,
        settings,
        "default",
        now,
        serde_json::from_value(request).unwrap(),
        || true,
    )
    .await
}

async fn prepare(host: &Host, store: &ActivityStore) -> (ActivitySettings, Value) {
    let mut data = host.data.write().await;
    let ActivityAccess::Open { settings, .. } = &mut data.activity else {
        unreachable!()
    };
    settings.retention_days = 31;
    settings.ignored_apps.push("ForbiddenLocal".into());
    let settings = settings.clone();
    let mut tx = store.pool().begin().await.unwrap();
    // A known 20-minute permissions failure. The next day's observation
    // closes the failure; the remainder is unknown, not sleep.
    let revoke = (start() + Span::hours(156)).timestamp_millis();
    query("UPDATE capture_intervals SET id=9 WHERE id=8")
        .execute(&mut *tx)
        .await
        .unwrap();
    query(
        "INSERT INTO capture_intervals(id,start_ms,end_ms,source,reason,content,reduced,clock_ms)
        VALUES(8,?,?,'local','permissions',0,0,0)",
    )
    .bind(revoke)
    .bind(revoke + 1_200_000)
    .execute(&mut *tx)
    .await
    .unwrap();
    // An excluded decoy outside screen coverage and a marker that expires
    // with the first day's evidence.
    let a = start() + Span::days(14);
    query("INSERT INTO timeline_sessions(app_name,started_at,ended_at,duration_ms,first_frame_id,last_frame_id,frame_count,status,category,confidence)
        VALUES('ForbiddenLocal',?,?,1000,0,0,1,'closed','coding',1)").bind(timestamp(a)).bind(timestamp(a+Span::seconds(1))).execute(&mut *tx).await.unwrap();
    query("UPDATE timeline_sessions SET app_name='EarlyFixture' WHERE id=2")
        .execute(&mut *tx)
        .await
        .unwrap();
    // Force a byte cut as well as a 300-row cut. The same app identity
    // has a short first occurrence, keeping the top-app metadata bounded.
    query("UPDATE timeline_sessions SET bundle_id='dev.synthetic' WHERE id BETWEEN 659 AND 839")
        .execute(&mut *tx)
        .await
        .unwrap();
    query("UPDATE timeline_sessions SET app_name=? WHERE id BETWEEN 660 AND 839")
        .bind("\\".repeat(6100))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    query("UPDATE dictation_history SET text='ForbiddenProfile' WHERE profile='work'")
        .execute(&data.notes)
        .await
        .unwrap();
    crate::mcp_server::tests::link_test_source(&mut data);
    let mut request = trace_request();
    let p = trace(store, &settings, data.now, request.clone())
        .await
        .unwrap();
    assert_eq!(p["denied"], 1);
    assert_eq!(p["recoverableSeconds"], 300);
    request["action"] = json!("confirm");
    request["token"] = p["token"].clone();
    let mut revoked = settings.clone();
    revoked.ignored_apps.push("Editor".into());
    assert!(trace(store, &revoked, data.now, request.clone())
        .await
        .is_err());
    let result = trace(store, &settings, data.now, request).await.unwrap();
    assert_eq!(result["addedSeconds"], 300);
    (settings, result["id"].clone())
}

async fn correct(store: &ActivityStore, settings: &ActivitySettings, now: DateTime<Utc>) {
    let a = (start() + Span::days(6)).timestamp_millis() + 10000;
    let mut request = json!({"action":"preview","revision":0,"edit":{"kind":"correction","fromMs":a,"toMs":a+1000,"objective":"Review","tags":["Review"]}});
    let preview = rules::execute(
        store,
        settings,
        now,
        serde_json::from_value(request.clone()).unwrap(),
        || true,
    )
    .await
    .unwrap();
    assert_eq!(preview["deltaMs"], 1000);
    request["action"] = json!("apply");
    request["token"] = preview["token"].clone();
    let mut revoked = settings.clone();
    revoked.ignored_apps.push("Code".into());
    assert!(rules::execute(
        store,
        &revoked,
        now,
        serde_json::from_value(request.clone()).unwrap(),
        || true
    )
    .await
    .is_err());
    rules::execute(
        store,
        settings,
        now,
        serde_json::from_value(request).unwrap(),
        || true,
    )
    .await
    .unwrap();
}

fn save(scenario: &str, name: &str, doc: &Value) {
    if let Some(dir) = std::env::var_os("CLOVY_MONTH_DIR") {
        let path = Path::new(&dir).join(format!("{scenario}-{name}.json"));
        std::fs::write(path, serde_json::to_vec(doc).unwrap()).unwrap();
    }
}

async fn today(store: &ActivityStore, settings: &ActivitySettings, data: &McpData) -> Value {
    let zone = FixedZone(chrono::FixedOffset::east_opt(0).unwrap());
    let now = data.now;
    let from = start();
    let to = from + Span::days(30);
    let ctx = ReportContext {
        store,
        settings,
        profile: "default",
        now,
        zone: &zone,
        meetings: &[],
    };
    let day = from + Span::days(6);
    let daily = ctx
        .insights(day.date_naive(), Period::Day, None, || true)
        .await
        .unwrap();
    let insights = ctx
        .insights(day.date_naive(), Period::Month, None, || true)
        .await
        .unwrap();
    let view = timeline::timeline_view(store, settings, from, to, now)
        .await
        .unwrap();
    // Today's live scope is intentionally empty. Exercise its project
    // breakdown separately under exactly the same ephemeral grant as the
    // relay, keeping the actual UI payload and its limitations unchanged.
    let ActivityAccess::Linked {
        scope, bindings, ..
    } = &data.activity
    else {
        unreachable!()
    };
    let mut linked = timeline::base_view(store, settings, from, to, now, &[])
        .await
        .unwrap();
    rules::project(store, settings, &mut linked, false, scope, bindings)
        .await
        .unwrap();
    let projects = json!(crate::day_intelligence::summary::projects(
        &linked.report,
        scope
    ));
    let durations: Vec<_> = projects
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| {
            p["executionMs"]
                .as_i64()
                .map(|ms| json!([ms, p["waitingMs"], p["delivered"]]))
        })
        .collect();
    let day_view = timeline::timeline_view(store, settings, day, day + Span::days(1), now)
        .await
        .unwrap();
    let detail = timeline::visible_session_detail(store, settings, 1652, now)
        .await
        .unwrap()
        .unwrap();
    let count = sources::dictations_between(&data.notes, "default", from, to, &zone, now).await;
    assert!(count.iter().all(|d| d.text == "private-dictation"));
    let day_dto = timeline::ActivityTimelineDto {
        report: Some(day_view.report),
        availability: timeline::Availability::Ready,
        message: None,
        capture_enabled: true,
        sessions: day_view.sessions,
        gaps: day_view.gaps,
        stats: day_view.stats,
    };
    json!({"scopedDurations":durations,"daily":daily,"insights":insights,"report":view.report,"sessions":view.sessions,"gaps":view.gaps,
        "dictationCount":count.len(),"dayView":day_dto,"detail":detail})
}

async fn cli(dir: &Path, view: &str) -> Value {
    let binary = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("clovy-mcp{}", std::env::consts::EXE_SUFFIX));
    let output = tokio::time::timeout(
        Duration::from_secs(120),
        tokio::process::Command::new(binary)
            .args([
                "activity",
                view,
                "--from",
                "2026-09-01T00:00:00Z",
                "--to",
                "2026-10-01T00:00:00Z",
                "--time-zone",
                "UTC",
                "--format",
                "json",
                "--dir",
            ])
            .arg(dir)
            .env_remove("OS_CLOVY_USE_PROD_DATA_DIR")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .expect("build clovy-mcp with cargo test --test mcp_server_stdio first");
    assert!(
        output.status.success(),
        "CLI {view} failed: {}",
        output.status
    );
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["complete"], true);
    assert_eq!(doc["hasMore"], false);
    assert!(doc["nextCursor"].is_null());
    doc
}

async fn pages(client: &Client, tool: &str, mut args: Value) -> Value {
    let mut result = Value::Null;
    let mut counts = vec![];
    let mut tokens = BTreeSet::new();
    loop {
        let (mut page, bytes) = client.call(tool, &args).await;
        assert!(bytes <= MAX_LINE_BYTES);
        assert!(page["continuations"].as_array().map_or(true, Vec::is_empty));
        let more = page["hasMore"].as_bool().unwrap();
        assert_eq!(page["complete"], !more);
        assert_eq!(page["truncated"], more);
        let mut n = 0;
        for key in ["sessions", "events", "tags", "gaps", "facts", "projects"] {
            if let Some(rows) = page[key].as_array() {
                assert!(rows.len() <= 300);
                if !matches!(key, "gaps" | "projects") {
                    n += rows.len();
                }
            }
        }
        counts.push((n, bytes));
        if more {
            let token = page["nextCursor"].as_str().unwrap();
            assert!(tokens.insert(token.to_owned()) && tokens.len() < 20);
            args["cursor"] = json!(token);
        } else {
            assert!(page["nextCursor"].is_null());
        }
        if result.is_null() {
            result = page;
        } else {
            assert!(page["totals"].is_null() && page["stats"].is_null());
            for key in ["coverage", "sources", "revision", "limitations"] {
                assert_eq!(page[key], result[key]);
            }
            for key in ["sessions", "events", "tags", "gaps", "facts", "projects"] {
                if let Some(rows) = page.get_mut(key).and_then(Value::as_array_mut) {
                    result[key].as_array_mut().unwrap().append(rows);
                }
            }
        }
        if !more {
            break;
        }
    }
    result["complete"] = json!(true);
    result["truncated"] = json!(false);
    result["hasMore"] = json!(false);
    result["pageSizes"] = json!(counts);
    result.as_object_mut().unwrap().remove("nextCursor");
    result
}

fn privacy(doc: &Value, expired: bool) {
    let s = doc.to_string();
    for marker in [
        "Forbidden",
        "private-dictation",
        "private-project",
        "private-task",
        "Incognito",
        "dev.hidden",
    ] {
        assert!(!s.contains(marker), "restricted fixture");
    }
    if expired {
        assert!(!s.contains("EarlyFixture"));
    }
}

// Hand-counted from month_fixture: the clipped left edge contributes
// one second; 300 ties 299 and owns none; 2198 owns two across midnight.
// At +60 hours a 31-day policy removes 1..551 and 2198. The excluded
// decoy subtracts one second of eligibility, outside the eight screen dates.
struct Expected {
    corrected: bool,
    expired: bool,
    imported: i64,
}
impl Expected {
    fn ms(&self) -> i64 {
        if self.expired {
            1_646_000
        } else {
            2_198_000
        }
    }
    fn takes(&self) -> i64 {
        if self.expired {
            5
        } else {
            7
        }
    }
    fn coverage(&self, c: &Value) {
        let cut = if self.expired { 129_600_000_i64 } else { 0 };
        let eligible = 2_591_999_000_i64 - cut;
        for field in ["basicMs", "contextualMs", "contentMs"] {
            assert_eq!(c[field], 604_800_000 - cut, "{field}");
        }
        assert_eq!(c["eligibleMs"], eligible);
        assert_eq!(c["expiredMs"], cut);
        assert_eq!(c["excludedMs"], 1000);
        assert_eq!(c["failureMs"], 1_200_000);
        assert_eq!(c["unknownMs"], 1_985_999_000);
        assert_eq!(c["recordedDays"], if self.expired { 7 } else { 8 });
        assert_eq!(c["partialDays"], 2);
        assert_eq!(c["importedOnlyMs"], self.imported);
        let combined = c["combined"].as_f64().unwrap() * eligible as f64;
        assert!((combined - (604_800_000 - cut + self.imported) as f64).abs() < 0.001);
    }
    fn rows(&self, rows: &Value, events: bool) {
        let mut ids = BTreeSet::new();
        let mut ms = 0;
        for row in rows.as_array().unwrap() {
            let id = row[if events { "sessionId" } else { "id" }]
                .as_i64()
                .unwrap();
            assert!(ids.insert(id));
            let corrected = self.corrected && id == 1652;
            let tag = if corrected { "Review" } else { "Build" };
            let absolute = if events {
                let a = &row["attribution"];
                let attr = if a.is_null() { row } else { a };
                assert_eq!(
                    attr["origin"],
                    if corrected { "correction" } else { "intent" }
                );
                assert_eq!(attr["confidence"], "verified");
                assert_eq!(attr["tags"], json!([tag]));
                row["endMs"].as_i64().unwrap() - row["startMs"].as_i64().unwrap()
            } else if let Some(value) = row["foregroundMs"].as_i64() {
                if id != 300 {
                    assert_eq!(row["projects"], json!([tag]));
                }
                value
            } else if id == 300 {
                0
            } else {
                row["durationMs"].as_i64().unwrap()
            };
            assert_eq!(
                absolute,
                match id {
                    300 => 0,
                    2198 => 2000,
                    _ => 1000,
                },
                "id {id}"
            );
            ms += absolute;
        }
        let expected: BTreeSet<i64> = (1..=2198)
            .filter(|i| (!self.expired || (552..2198).contains(i)) && (!events || *i != 300))
            .collect();
        assert!(
            ids == expected,
            "unexpected IDs: {} missing or extra",
            ids.symmetric_difference(&expected).count()
        );
        assert_eq!(ms, self.ms());
    }
    fn report(&self, doc: &Value, view: &str) {
        privacy(doc, self.expired);
        let ui = view == "today";
        let totals = &doc[if ui { "report" } else { "totals" }];
        let meta = if ui { totals } else { doc };
        self.coverage(&meta["coverage"]);
        assert_eq!(totals["foregroundMs"], self.ms());
        assert_eq!(totals["unclassifiedMs"], self.ms());
        for field in ["interactionMs", "estimatedFocusMs", "meetingMs"] {
            assert_eq!(totals[field], 0);
        }
        if ui {
            assert_eq!(doc["dictationCount"], self.takes());
            assert!(totals["agentMs"].is_null());
            assert_eq!(
                doc["scopedDurations"],
                if self.expired {
                    json!([])
                } else {
                    json!([[300, 100, 0]])
                }
            );
            for m in [
                &doc["insights"]["monthly"],
                &doc["insights"]["comparison"]["current"]["measurement"],
            ] {
                self.coverage(&m["coverage"]);
                assert_eq!(m["foregroundMs"], self.ms());
            }
            assert_eq!(doc["insights"]["comparison"]["current"]["focusMs"], 0);
            self.rows(&totals["objectives"]["pieces"], true);
        } else {
            assert_eq!(doc["timeZone"], "UTC");
            let sources = &doc["sources"];
            assert_eq!(sources["dictations"]["count"], self.takes());
            assert_eq!(sources["dictations"]["recordedDays"], self.takes());
            assert_eq!(sources["screen"]["state"], "partial");
            assert_eq!(sources["trace"]["importedOnlyMs"], self.imported);
            assert_eq!(sources["trace"]["interaction"], false);
            assert_eq!(
                totals["agentMs"],
                if self.expired {
                    Value::Null
                } else {
                    json!(300)
                }
            );
            let limits = doc["limitations"].as_array().unwrap();
            for field in [
                "partial",
                "captureFailure",
                "unknownIntervals",
                "dictationRetention",
                "externalSourcesUnavailable",
            ] {
                assert!(limits.contains(&json!(field)));
            }
            for field in ["originExpired", "noVerifiedAgentEvents"] {
                assert_eq!(limits.contains(&json!(field)), self.expired);
            }
        }
        match view {
            "events" => self.rows(&doc["events"], true),
            "tags" => {
                let mut tags = vec![
                    json!({"tag":"Build","foregroundMs":self.ms()-if self.corrected{1000}else{0}}),
                ];
                if self.corrected {
                    tags.push(json!({"tag":"Review","foregroundMs":1000}));
                }
                assert_eq!(doc["tags"], json!(tags));
            }
            _ => self.rows(&doc["sessions"], false),
        }
        if matches!(view, "today" | "report") {
            let gaps = doc["gaps"].as_array().unwrap();
            assert_eq!(gaps.len(), 352);
            assert_eq!(
                gaps.iter().filter(|g| g["kind"] == "permissions").count(),
                1
            );
            assert_eq!(
                gaps.iter()
                    .map(|g| g["id"].as_i64().unwrap())
                    .collect::<BTreeSet<_>>()
                    .len(),
                352
            );
        }
    }
}

/// Run with TZ=UTC after building the companion binary. Time is controlled
/// in McpData, not by changing the system clock or global process state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires TZ=UTC and the clovy-mcp executable produced by --test mcp_server_stdio"]
async fn activity_stage8_reconcile() {
    let host = Host::start().await;
    let store = host.store().await;
    let (settings, batch) = prepare(&host, &store).await;
    let client = Client::open(&host.dir);
    let mut old = month_range();
    let mut early = month_range();
    let mut local = month_range();
    for name in ["initial", "corrected", "expired", "undone"] {
        let now = host.data.read().await.now;
        match name {
            "corrected" => correct(&store, &settings, now).await,
            "expired" => host.data.write().await.now += Span::hours(60),
            "undone" => {
                trace(&store, &settings, now, json!({"action":"undo","id":batch}))
                    .await
                    .unwrap();
            }
            _ => {}
        }
        if name != "initial" {
            client.denied(REPORT, &old, "activity_cursor_invalid").await;
        }
        let expected = Expected {
            expired: matches!(name, "expired" | "undone"),
            corrected: name != "initial",
            imported: if name == "undone" { 0 } else { 300_000 },
        };
        let data = host.data.read().await;
        let doc = today(&store, &settings, &data).await;
        drop(data);
        save(name, "today", &doc);
        expected.report(&doc, "today");
        let history = pages(&client, "get_project_history", month_range()).await;
        privacy(&history, expected.expired);
        save(name, "history", &history);
        let facts = history["facts"].as_array().unwrap();
        let mut refs = BTreeSet::new();
        assert!(facts
            .iter()
            .all(|f| refs.insert(f["reference"].as_str().unwrap())));
        let count = if expected.expired { 1646 } else { 2197 };
        assert_eq!(
            facts
                .iter()
                .filter(|f| f["kind"] == "objective" && f["certainty"] == "confirmed")
                .count(),
            count
        );
        assert_eq!(
            doc["insights"]["history"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["facts"].as_array().unwrap().len())
                .sum::<usize>(),
            count
        );
        let (agent, _) = client.call("get_agent_productivity", &month_range()).await;
        privacy(&agent, expected.expired);
        save(name, "agent", &agent);
        if !expected.expired {
            assert_eq!(agent["agents"][0]["executionMs"], 300);
            assert_eq!(agent["agents"][0]["waitingMs"], 100);
            assert_eq!(agent["agents"][0]["delivered"], 0);
            early["reference"] =
                facts.iter().find(|f| f["kind"] == "execution").unwrap()["reference"].clone();
        } else {
            assert_eq!(agent["state"], "unavailable");
            let (unavailable, _) = client.call("get_activity_evidence", &early).await;
            assert_eq!(unavailable, json!({"state":"unavailable"}));
        }
        if name == "corrected" {
            local["reference"] = facts
                .iter()
                .find(|f| f["startMs"] == 1788739210000_i64)
                .unwrap()["reference"]
                .clone();
        }
        if expected.corrected {
            let (evidence, _) = client.call("get_activity_evidence", &local).await;
            assert_eq!(evidence["evidence"]["source"], "local");
            assert_eq!(evidence["evidence"]["certainty"], "confirmed");
        }
        for view in ["report", "sessions", "events", "tags"] {
            let mut args = month_range();
            args["view"] = json!(view);
            let mcp = pages(&client, REPORT, args).await;
            save(name, &format!("mcp-{view}"), &mcp);
            expected.report(&mcp, view);
            if view != "tags" {
                let sizes = mcp["pageSizes"].as_array().unwrap();
                assert!(sizes.iter().any(|p| p[0] == 300));
                assert!(sizes
                    .iter()
                    .any(|p| p[0].as_u64().unwrap() < 300 && p[1].as_u64().unwrap() > 4_000_000));
            }
            let export = cli(&host.dir, view).await;
            save(name, &format!("cli-{view}"), &export);
            expected.report(&export, view);
            eprintln!(
                "{name} {view}: {} ms, pages {}",
                expected.ms(),
                mcp["pageSizes"]
            );
        }
        old["cursor"] = client.call(REPORT, &month_range()).await.0["nextCursor"].clone();
        assert!(old["cursor"].is_string());
        if name == "initial" {
            use crate::activity::sources::Source;
            let mut data = host.data.write().await;
            let ActivityAccess::Linked { scope, .. } = &mut data.activity else {
                unreachable!()
            };
            scope.disable(Source::Zeron);
            drop(data);
            client.denied(REPORT, &old, "activity_cursor_invalid").await;
            let (hidden, _) = client.call("get_activity_evidence", &early).await;
            assert_eq!(hidden, json!({"state":"unavailable"}));
            let (revoked, _) = client.call(REPORT, &month_range()).await;
            assert!(revoked["totals"]["agentMs"].is_null());
            assert_eq!(revoked["totals"]["foregroundMs"], expected.ms());
            privacy(&revoked, false);
            let mut data = host.data.write().await;
            let ActivityAccess::Linked { scope, .. } = &mut data.activity else {
                unreachable!()
            };
            scope.enable(Source::Zeron);
        }
        host.data.write().await.profile = "work".into();
        client.denied(REPORT, &old, "activity_cursor_invalid").await;
        let (work, _) = client.call(REPORT, &month_range()).await;
        assert_eq!(work["sources"]["dictations"]["count"], 1);
        assert!(work["totals"]["agentMs"].is_null());
        privacy(&work, expected.expired);
        host.data.write().await.profile = "default".into();
    }
    client.close().await;
    host.listener.stop_and_wait().await;
}
