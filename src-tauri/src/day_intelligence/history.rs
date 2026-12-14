//! Project memory is a read-time projection over the authorized period.
//! The encrypted index contains no names, excerpts or connector identifiers.
use super::db;
use crate::activity::{
    attribution::{opaque, Confidence, Origin},
    settings::{ActivitySettings, Layer},
    sources::{Kind, Scope},
    store::{ActivityStore, StoreError},
    timeline::stats::ActivityReport,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Certainty {
    Observed,
    Confirmed,
    Estimated,
    Unavailable,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub reference: String,
    pub project: String,
    pub item: Option<String>,
    pub kind: String,
    pub certainty: Certainty,
    pub start_ms: i64,
    pub end_ms: i64,
    pub origin_expired: bool,
    #[serde(skip)]
    pub(crate) source: String,
    #[serde(skip)]
    pub(super) dependencies: Vec<String>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProjectHistory {
    pub project: String,
    pub name: Option<String>,
    pub facts: Vec<Fact>,
    pub delivery: Certainty,
    pub human_ms: i64,
    pub execution_ms: Option<i64>,
}

pub(crate) struct Window<'a> {
    pub store: &'a ActivityStore,
    pub settings: &'a ActivitySettings,
    pub scope: &'a Scope,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub now: DateTime<Utc>,
}

impl Window<'_> {
    /// Evidence is supplied by the authorized projection, never by the
    /// renderer. Old index entries alone cannot authorize a source.
    pub async fn read(&self, report: &ActivityReport) -> Result<Vec<ProjectHistory>, StoreError> {
        self.project(report, true).await
    }
    /// Queries by external clients never materialize or evict memory.
    pub(crate) async fn project(
        &self,
        report: &ActivityReport,
        persist: bool,
    ) -> Result<Vec<ProjectHistory>, StoreError> {
        let from = self
            .from
            .max(self.settings.floor(Layer::Project, self.now))
            .timestamp_millis();
        let to = self.to.min(self.now).timestamp_millis();
        if from >= to {
            return Ok(vec![]);
        }
        let detail = self.settings.detail_floor(self.now).timestamp_millis();
        let owner = self.scope.owner();
        let salt = db::memory_namespace(self.store, owner).await?;
        let digest = |s: &str| opaque(&salt, s);
        let mut names = HashMap::new();
        let mut facts = vec![];
        let mut add = |project: &str,
                       item: Option<&str>,
                       kind: &str,
                       certainty: Certainty,
                       start: i64,
                       end: i64,
                       source: &str,
                       deps: Vec<String>| {
            let a = start.max(from);
            let b = end.min(to);
            if a >= b {
                return;
            }
            let reference =
                digest(&serde_json::json!([project, item, kind, a, b, source, deps]).to_string());
            facts.push(Fact {
                reference,
                project: project.into(),
                item: item.map(digest),
                kind: kind.into(),
                certainty,
                start_ms: a,
                end_ms: b,
                origin_expired: false,
                source: source.into(),
                dependencies: deps,
            });
        };
        for p in report.objectives.iter().flat_map(|o| &o.pieces) {
            let attr = &p.attribution;
            let Some(name) = attr.objective.as_ref().filter(|_| {
                !p.interruption
                    && !attr.pending
                    && !attr.references.is_empty()
                    && attr.origin != Origin::Link
            }) else {
                continue;
            };
            let project = digest(name);
            names.insert(project.clone(), name.clone());
            let certainty = match (attr.confidence, attr.origin) {
                (Confidence::Estimated, _) => Certainty::Estimated,
                (Confidence::Unknown, _) => Certainty::Unavailable,
                (_, Origin::Correction | Origin::Intent) => Certainty::Confirmed,
                _ => Certainty::Observed,
            };
            let mut deps: Vec<_> = attr.references.iter().map(|r| digest(r)).collect();
            deps.push(digest(&format!("session:{}", p.session_id)));
            add(
                &project,
                None,
                "objective",
                certainty,
                p.start_ms,
                p.end_ms,
                "local",
                deps.clone(),
            );
            for &(lo, hi) in
                &report.interactions[report.interactions.partition_point(|s| s.1 <= p.start_ms)..]
            {
                if lo >= p.end_ms {
                    break;
                }
                add(
                    &project,
                    None,
                    "human",
                    Certainty::Observed,
                    lo.max(p.start_ms),
                    hi.min(p.end_ms),
                    "local",
                    deps.clone(),
                );
            }
        }
        let mut runs = HashMap::new();
        let mut completed = HashMap::new();
        // Check the origin before pairing a result with a later acceptance
        // or reopening. The write transaction also validates the revision.
        let removed: Vec<(i64, i64)> = sqlx::query_as::query_as(
            "SELECT start_ms,end_ms FROM activity_removals WHERE start_ms<? AND end_ms>?",
        )
        .bind(to)
        .bind(from)
        .fetch_all(self.store.pool())
        .await?;
        for event in self.scope.reconcile(&report.events) {
            if removed.iter().any(|&(a, b)| (a..b).contains(&event.at)) {
                continue;
            }
            if event.at < detail.max(from) || event.at >= to {
                continue;
            }
            let project = digest(&event.project_ref);
            let item = event.external_ref.as_str();
            let source = format!("{:?}", event.source);
            let evidence = digest(
                &serde_json::json!([source, item, event.kind, event.run_ref, event.at]).to_string(),
            );
            let key = (project.clone(), source.clone(), item.to_string());
            let mut deps = vec![evidence.clone()];
            let kind = match event.kind {
                Kind::Result => {
                    completed.insert(key.clone(), evidence.clone());
                    "completed"
                }
                Kind::Reopened | Kind::Accepted => {
                    let Some(origin) = completed.get(&key) else {
                        continue;
                    };
                    deps.push(origin.clone());
                    if event.kind == Kind::Reopened {
                        completed.remove(&key);
                        "reopened"
                    } else {
                        "delivered"
                    }
                }
                Kind::Blocked => "blocked",
                Kind::Failed => "failed",
                Kind::Approval => "decision",
                Kind::Run => "started",
                Kind::Wait => "waiting",
                _ => "objective",
            };
            if let Some(run) = event.run_ref {
                let run_key = (key, run);
                if let Some((start, origin)) = runs.remove(&run_key) {
                    add(
                        &project,
                        Some(item),
                        "execution",
                        Certainty::Observed,
                        start,
                        event.at,
                        &source,
                        vec![origin, evidence.clone()],
                    );
                }
                if event.kind == Kind::Run {
                    runs.insert(run_key, (event.at, evidence));
                }
            }
            let certainty = if matches!(event.kind, Kind::Accepted | Kind::Approval) {
                Certainty::Confirmed
            } else {
                Certainty::Observed
            };
            add(
                &project,
                Some(item),
                kind,
                certainty,
                event.at,
                event.at + 1,
                &source,
                deps,
            );
        }
        let revision = report.objectives.as_ref().map_or(0, |o| o.revision);
        let mut authorized = db::project_facts(self, revision, facts, persist).await?;
        authorized.sort_by_key(|f| (f.start_ms, f.end_ms));
        let mut grouped = BTreeMap::<String, Vec<Fact>>::new();
        for fact in authorized {
            grouped.entry(fact.project.clone()).or_default().push(fact);
        }
        Ok(grouped
            .into_iter()
            .map(|(project, facts)| {
                let duration = |kind: &str| {
                    let spans = crate::activity::timeline::stats::union(
                        facts
                            .iter()
                            .filter(|f| f.kind == kind)
                            .map(|f| (f.start_ms, f.end_ms))
                            .collect(),
                    );
                    (!spans.is_empty()).then(|| spans.into_iter().map(|(a, b)| b - a).sum::<i64>())
                };
                let delivery = if facts
                    .iter()
                    .rev()
                    .find(|f| {
                        matches!(
                            f.kind.as_str(),
                            "delivered" | "reopened" | "failed" | "blocked" | "completed"
                        )
                    })
                    .is_some_and(|f| f.kind == "delivered")
                {
                    Certainty::Confirmed
                } else {
                    Certainty::Unavailable
                };
                ProjectHistory {
                    name: names.remove(&project),
                    project,
                    human_ms: duration("human").unwrap_or(0),
                    execution_ms: duration("execution"),
                    delivery,
                    facts,
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::sources::Source;
    use crate::day_intelligence::test_support::*;
    use chrono::Duration;
    use serde_json::json;

    #[tokio::test]
    async fn retention_stage5_two_days_reopened_without_acceptance_revoked_between_reads() {
        let (_dir, store) = store().await;
        let mut alice = Scope::new("a");
        alice.enable(Source::Zeron);
        let mut bob = Scope::new("b");
        bob.enable(Source::Zeron);
        let from = local(10, 0);
        let now = from + Duration::days(2);
        let settings = settings();
        let mut report = ActivityReport::default();
        for (kind, ms) in [
            (Kind::Run, 0),
            (Kind::Approval, 20_000),
            (Kind::Run, 25_000),
            (Kind::Result, 50_000),
            (Kind::Blocked, 53_000),
            (Kind::Reopened, 86_400_000),
        ] {
            report.events.push(
                alice
                    .zeron(
                        "private/path",
                        "same-item",
                        Some("private-run"),
                        kind,
                        from.timestamp_millis() + ms,
                    )
                    .unwrap(),
            );
        }
        report.events.push(
            bob.zeron(
                "private/path",
                "same-item",
                Some("private-run"),
                Kind::Accepted,
                from.timestamp_millis() + 51_000,
            )
            .unwrap(),
        );
        async fn read(
            scope: &Scope,
            store: &ActivityStore,
            settings: &ActivitySettings,
            report: &ActivityReport,
        ) -> Vec<ProjectHistory> {
            let from = local(10, 0);
            let now = from + Duration::days(2);
            Window {
                scope,
                store,
                settings,
                from,
                to: now,
                now,
            }
            .read(report)
            .await
            .unwrap()
        }
        let result = read(&alice, &store, &settings, &report).await;
        let row = &result[0];
        assert_eq!(row.execution_ms, Some(45_000));
        assert_eq!(row.delivery, Certainty::Unavailable);
        let steps = row
            .facts
            .iter()
            .filter(|f| matches!(f.kind.as_str(), "completed" | "reopened"))
            .collect::<Vec<_>>();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].item, steps[1].item);
        assert!(steps[0].start_ms < steps[1].start_ms);
        assert!(row.facts.iter().any(|f| f.kind == "blocked"));
        assert!(row.facts.iter().any(|f| f.kind == "decision"));
        assert!(!json!(row).to_string().contains("private"));
        assert!(read(&bob, &store, &settings, &report).await.is_empty());
        alice.disable(Source::Zeron);
        assert!(read(&alice, &store, &settings, &report).await.is_empty());
        let count: i64 = sqlx::query_scalar::query_scalar("SELECT count(*) FROM fact_dependencies")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(count, 0);
        assert!(Window {
            store: &store,
            settings: &settings,
            scope: &alice,
            from,
            to: now,
            now
        }
        .read(&report)
        .await
        .unwrap()
        .is_empty());
    }
}
