//! Pure precedence resolver. No file access, wall clock, network or inference.
use super::sources::{Scope, SourceEvent};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(crate) fn opaque(namespace: &str, value: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{}:{namespace}{value}", namespace.len()))
    )
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Attribution {
    pub objective: Option<String>,
    pub tags: Vec<String>,
    pub origin: Origin,
    pub confidence: Confidence,
    pub references: Vec<String>,
    pub pending: bool,
}
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Correction,
    Intent,
    Rule,
    Link,
    Root,
    Local,
    Suggestion,
    #[default]
    Unknown,
}
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Confidence {
    Verified,
    Estimated,
    #[default]
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub objective: String,
    pub tags: Vec<String>,
    pub reference: String,
    pub priority: i64,
}
#[derive(Default)]
pub struct Evidence<'a> {
    pub correction: Option<Candidate>,
    pub intent: Option<Candidate>,
    pub links: &'a [SourceEvent],
    pub roots: Vec<Candidate>,
    pub local: Option<Candidate>,
    pub accepted_suggestion: Option<Candidate>,
}

pub fn resolve_attribution(
    evidence: &Evidence<'_>,
    rules: &[Candidate],
    scope: &Scope,
) -> Attribution {
    let links: Vec<_> = scope
        .reconcile(evidence.links)
        .into_iter()
        .map(|e| Candidate {
            objective: format!("#{}", &e.project_ref[..12]),
            tags: vec![],
            reference: e.external_ref,
            priority: 0,
        })
        .collect();
    for (origin, candidates) in [
        (Origin::Correction, evidence.correction.as_slice()),
        (Origin::Intent, evidence.intent.as_slice()),
        (Origin::Rule, rules),
        (Origin::Link, links.as_slice()),
        (Origin::Root, evidence.roots.as_slice()),
        (Origin::Local, evidence.local.as_slice()),
        (Origin::Suggestion, evidence.accepted_suggestion.as_slice()),
    ] {
        let Some(best) = candidates.iter().map(|s| s.priority).max() else {
            continue;
        };
        let mut result = Attribution {
            origin,
            ..Default::default()
        };
        for c in candidates.iter().filter(|c| c.priority == best) {
            result.pending |= result.objective.as_ref().is_some_and(|o| o != &c.objective);
            result.objective = Some(c.objective.clone());
            result.references.push(opaque("evidence", &c.reference));
            for tag in &c.tags {
                if !result.tags.contains(tag) {
                    result.tags.push(tag.clone());
                }
            }
        }
        result.references.sort();
        result.references.dedup();
        if result.pending {
            result.objective = None;
            result.tags.clear();
        } else {
            result.confidence = if matches!(origin, Origin::Local | Origin::Suggestion) {
                Confidence::Estimated
            } else {
                Confidence::Verified
            };
        }
        return result;
    }
    Attribution::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::sources::{Kind, Source};
    fn hint(name: &str, priority: i64) -> Candidate {
        Candidate {
            objective: name.into(),
            tags: vec![],
            reference: format!("private/{name}"),
            priority,
        }
    }
    #[test]
    fn objectives_priority_ties_and_revocable_links() {
        let mut scope = Scope::new("synthetic");
        scope.enable(Source::Zeron);
        let links = [scope
            .zeron("issue", "thread", None, Kind::Conversation, 1)
            .unwrap()];
        let mut e = Evidence {
            roots: vec![hint("root", 0)],
            local: Some(hint("local", 0)),
            accepted_suggestion: Some(hint("suggestion", 0)),
            links: &links,
            ..Default::default()
        };
        assert_eq!(resolve_attribution(&e, &[], &scope).origin, Origin::Link);
        scope.disable(Source::Zeron);
        assert_eq!(resolve_attribution(&e, &[], &scope).origin, Origin::Root);
        let mut rules = vec![hint("a", 1), hint("b", 1)];
        let tie = resolve_attribution(&e, &rules, &scope);
        assert!(tie.pending && tie.objective.is_none());
        rules.push(hint("c", 2));
        assert_eq!(
            resolve_attribution(&e, &rules, &scope).objective.as_deref(),
            Some("c")
        );
        e.intent = Some(hint("intent", 1));
        assert_eq!(
            resolve_attribution(&e, &rules, &scope).origin,
            Origin::Intent
        );
        e.correction = Some(hint("manual", 1));
        let first = resolve_attribution(&e, &rules, &scope);
        assert_eq!(first.origin, Origin::Correction);
        assert_eq!(first.references[0].len(), 64);
        assert!(!serde_json::to_string(&first).unwrap().contains("private/"));
        assert_eq!(
            resolve_attribution(
                &Evidence {
                    local: e.local,
                    accepted_suggestion: e.accepted_suggestion,
                    ..Default::default()
                },
                &[],
                &scope
            )
            .origin,
            Origin::Local
        );
    }
}
