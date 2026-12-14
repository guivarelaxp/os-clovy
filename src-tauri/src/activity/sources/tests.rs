use super::*;
use crate::connectors::{
    github::{GithubPullRequest, GithubRepository},
    linear::LinearIssueSummary,
};
#[test]
fn objectives_optional_events_are_namespaced_and_reconcile_only_with_consent() {
    let mut scope = Scope::new("test");
    let mut events = vec![];
    for source in [Source::Zeron, Source::Aside] {
        scope.enable(source);
        for (i, kind) in [
            Kind::Conversation,
            Kind::Page,
            Kind::Run,
            Kind::CommandRef,
            Kind::Wait,
            Kind::Approval,
            Kind::Result,
            Kind::Reopened,
        ]
        .into_iter()
        .enumerate()
        {
            let event = scope
                .event(source, "item-1", "delivery", Some("run-1"), kind, i as i64)
                .unwrap();
            assert!(!serde_json::to_string(&event).unwrap().contains("item-1"));
            events.extend([event.clone(), event]);
        }
    }
    let normalized = scope.reconcile(&events);
    assert_eq!(normalized.len(), 16);
    assert_ne!(normalized[0].external_ref, normalized[1].external_ref);
    assert_eq!(normalized[0].external_ref, normalized[2].external_ref);
    assert_eq!(
        scope
            .reconcile(&normalized[..6])
            .iter()
            .filter(|e| e.kind == Kind::Reopened)
            .count(),
        0
    );
    assert!(scope.reconcile(&normalized[14..]).is_empty());
    scope.disable(Source::Zeron);
    assert_eq!(scope.reconcile(&events).len(), 8);
    let mut other = Scope::new("other");
    other.enable(Source::Aside);
    assert!(other.reconcile(&events).is_empty());
    assert!(Scope::new("test")
        .event(Source::Aside, "item", "a", None, Kind::Page, 1)
        .is_none());
}
#[tokio::test]
async fn objectives_connector_dtos_link_without_bodies_offline_or_cross_profile_evidence() {
    let mut scope = Scope::new("test");
    for s in [Source::Github, Source::Linear, Source::Aside, Source::Zeron] {
        scope.enable(s);
    }
    let repo = GithubRepository {
        full_name: "org/demo".into(),
        html_url: "https://github.com/org/demo".into(),
        private: true,
        description: None,
        default_branch: "main".into(),
    };
    let pr = GithubPullRequest {
        number: 4,
        title: "private".into(),
        body: Some("private".into()),
        body_truncated: false,
        state: "merged".into(),
        draft: false,
        head_ref: "demo".into(),
        head_sha: String::new(),
        base_ref: "main".into(),
        base_sha: String::new(),
        mergeable_state: None,
        changed_files: 1,
        additions: 1,
        deletions: 1,
        html_url: "https://github.com/org/demo/pull/4".into(),
        updated_at: String::new(),
    };
    let issue = LinearIssueSummary {
        id: "team-id-1".into(),
        identifier: "D-1".into(),
        title: "private".into(),
        state_name: "Done".into(),
        state_type: "completed".into(),
        priority: 2,
        assignee_name: None,
        team_key: "D".into(),
        updated_at: String::new(),
        url: "https://linear.app/org/issue/D-1".into(),
    };
    let mut events = scope.github("item", &repo, Some(&pr), 10);
    events.extend(scope.linear("item", &issue, 12));
    events.extend(scope.aside(
        "item",
        "page",
        "https://demo.invalid/check?test=1",
        false,
        14,
    ));
    events.extend(scope.zeron("item", "thread", None, Kind::Conversation, 15));
    assert_eq!(events.len(), 5);
    assert!(events
        .iter()
        .all(|e| e.project_ref == events[0].project_ref && e.kind != Kind::Approval));
    assert!(!serde_json::to_string(&events).unwrap().contains("private"));
    assert!(scope.telegram("item", &["peer"], 11).is_none());
    scope.enable(Source::Telegram);
    assert!(scope.telegram("item", &["peer", "other"], 11).is_none());
    events.extend(scope.telegram("item", &["peer"], 11));
    assert_eq!(scope.reconcile(&events).len(), 6);
    assert!(scope
        .aside("item", "page", "https://example.invalid", true, 12)
        .is_none());
    assert!(scope.zeron("item", "", None, Kind::Run, 12).is_none());
    let mut ambiguous = repo.clone();
    ambiguous.full_name = "org/demo-fork".into();
    assert!(scope.github("item", &ambiguous, Some(&pr), 1).is_empty());
    use crate::activity::{
        key::MemoryKeyStore, rules, settings::ActivitySettings, store::ActivityStore, timeline,
    };
    use chrono::DateTime;
    let dir = tempfile::tempdir().unwrap();
    let store = ActivityStore::open(&dir.path().join("synthetic.db"), &MemoryKeyStore::default())
        .await
        .unwrap();
    let settings = ActivitySettings::default();
    let from = DateTime::from_timestamp_millis(0).unwrap();
    let to = DateTime::from_timestamp_millis(60000).unwrap();
    let mut bound = vec![];
    for (index, event) in events.iter_mut().enumerate() {
        let id = index as i64 + 1;
        let start = index as i64 * 10000;
        event.at = start;
        sqlx::query::query("INSERT INTO timeline_sessions(app_name,started_at,ended_at,duration_ms,first_frame_id,last_frame_id,frame_count,status,category) VALUES(?,?,?,10000,?,?,1,'closed','idle_personal')")
            .bind(format!("Fixture {id}")).bind(crate::activity::store::timestamp(DateTime::from_timestamp_millis(start).unwrap())).bind(crate::activity::store::timestamp(DateTime::from_timestamp_millis(start+10000).unwrap()))
            .bind(id).bind(id).execute(store.pool()).await.unwrap();
        bound.push((id, event.clone()));
    }
    let mut view = timeline::base_view(&store, &settings, from, to, to, &[])
        .await
        .unwrap();
    rules::project(&store, &settings, &mut view, false, &scope, &bound)
        .await
        .unwrap();
    let o = view.report.objectives.as_ref().unwrap();
    assert_eq!(o.blocks.len(), 1);
    assert_eq!(o.blocks[0].duration_ms, 60000);
    assert_eq!(o.pieces[0].attribution.references.len(), 1);
    assert_eq!(view.report.agent_ms, None);
    let mut other = Scope::new("other");
    other.enable(Source::Github);
    rules::project(&store, &settings, &mut view, false, &other, &bound)
        .await
        .unwrap();
    assert_eq!(view.report.objectives.as_ref().unwrap().attributed_ms, 0);
    scope.disable(Source::Github);
    rules::project(&store, &settings, &mut view, false, &scope, &bound)
        .await
        .unwrap();
    assert_eq!(
        view.report.objectives.as_ref().unwrap().attributed_ms,
        40000
    );
    rules::project(&store, &settings, &mut view, false, &scope, &[])
        .await
        .unwrap();
    assert_eq!(view.report.foreground_ms, 60000);
    assert!(view.report.objectives.as_ref().unwrap().blocks.is_empty());

    assert_eq!(scope.reconcile(&events).len(), 4);
    scope.disable(Source::Linear);
    assert_eq!(scope.reconcile(&events).len(), 3);
}
