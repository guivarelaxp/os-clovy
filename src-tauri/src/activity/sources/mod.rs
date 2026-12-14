//! Optional, reference-only evidence. No transcript, command text, credentials
//! or client approval can be inferred from a window or a pull request.
use super::{attribution::opaque, timeline::context::committed_url};
use crate::connectors::{
    github::{GithubPullRequest, GithubRepository},
    linear::LinearIssueSummary,
};
use serde::Serialize;
use std::collections::{BTreeSet, HashSet};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Zeron,
    Aside,
    Github,
    Linear,
    Telegram,
    CodingAgent,
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Conversation,
    Page,
    Repository,
    PullRequest,
    Issue,
    Run,
    CommandRef,
    Wait,
    Approval,
    Result,
    Reopened,
    Accepted,
    Blocked,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEvent {
    pub source: Source,
    pub external_ref: String,
    pub project_ref: String,
    pub run_ref: Option<String>,
    pub kind: Kind,
    pub at: i64,
    pub scope: String,
}
#[derive(Clone)]
pub struct Scope {
    profile: String,
    enabled: BTreeSet<Source>,
}
impl Scope {
    pub(crate) fn owner(&self) -> &str {
        &self.profile
    }
    /// A fresh scope has no external grant. Only the owner of an authorized
    /// feed may enable one; there is no renderer route for submitting events.
    pub fn new(profile: &str) -> Self {
        Self {
            profile: opaque("scope", profile),
            enabled: BTreeSet::new(),
        }
    }
    pub fn enable(&mut self, source: Source) {
        self.enabled.insert(source);
    }
    pub fn disable(&mut self, source: Source) {
        self.enabled.remove(&source);
    }
    pub fn unavailable(&self) -> Vec<Source> {
        [
            Source::Zeron,
            Source::Aside,
            Source::Github,
            Source::Linear,
            Source::Telegram,
            Source::CodingAgent,
        ]
        .into_iter()
        .filter(|s| !self.enabled.contains(s))
        .collect()
    }
    fn event(
        &self,
        source: Source,
        external: &str,
        project: &str,
        run: Option<&str>,
        kind: Kind,
        at: i64,
    ) -> Option<SourceEvent> {
        if !self.enabled.contains(&source)
            || external.trim().is_empty()
            || project.trim().is_empty()
            || run.is_some_and(|s| s.trim().is_empty())
        {
            return None;
        }
        let namespace = format!("{}:{source:?}", self.profile);
        Some(SourceEvent {
            source,
            external_ref: opaque(&namespace, external),
            project_ref: opaque(&self.profile, project),
            run_ref: run.map(|r| opaque(&namespace, r)),
            kind,
            at,
            scope: self.profile.clone(),
        })
    }
    pub fn reconcile(&self, events: &[SourceEvent]) -> Vec<SourceEvent> {
        let mut seen = HashSet::new();
        let mut completed = std::collections::HashMap::new();
        let mut sorted: Vec<_> = events
            .iter()
            .filter(|e| {
                e.scope == self.profile
                    && self.enabled.contains(&e.source)
                    && e.project_ref.len() == 64
                    && e.project_ref.bytes().all(|b| b.is_ascii_hexdigit())
                    && seen.insert(*e)
            })
            .cloned()
            .collect();
        sorted.sort_by_key(|e| (e.at, e.source, e.kind));
        sorted.retain(|e| {
            let key = (e.source, e.external_ref.clone(), e.project_ref.clone());
            match e.kind {
                Kind::Result => {
                    completed.insert(key, e.at);
                    true
                }
                Kind::Reopened if completed.get(&key).is_some_and(|at| *at < e.at) => {
                    completed.remove(&key);
                    true
                }
                Kind::Reopened => false,
                Kind::Accepted => completed.get(&key).is_some_and(|at| *at < e.at),
                _ => true,
            }
        });
        sorted
    }
    pub(crate) fn coding(
        &self,
        project: &str,
        source: crate::coding_agents::SourceId,
        id: &str,
        at: i64,
    ) -> Option<SourceEvent> {
        if id.trim().is_empty() {
            return None;
        }
        self.event(
            Source::CodingAgent,
            &format!("{}:{id}", source.as_str()),
            project,
            None,
            Kind::Conversation,
            at,
        )
    }
    pub fn zeron(
        &self,
        project: &str,
        id: &str,
        run: Option<&str>,
        kind: Kind,
        at: i64,
    ) -> Option<SourceEvent> {
        if matches!(
            kind,
            Kind::Run | Kind::CommandRef | Kind::Wait | Kind::Approval | Kind::Result
        ) && run.is_none()
        {
            return None;
        }
        self.event(Source::Zeron, id, project, run, kind, at)
    }
    pub fn aside(
        &self,
        project: &str,
        id: &str,
        url: &str,
        editing: bool,
        at: i64,
    ) -> Option<SourceEvent> {
        committed_url(url, editing)?;
        self.event(Source::Aside, id, project, None, Kind::Page, at)
    }
    pub fn telegram(&self, project: &str, ids: &[&str], at: i64) -> Option<SourceEvent> {
        let [id] = ids else { return None };
        self.event(Source::Telegram, id, project, None, Kind::Conversation, at)
    }
    pub fn github(
        &self,
        project: &str,
        repo: &GithubRepository,
        pr: Option<&GithubPullRequest>,
        at: i64,
    ) -> Vec<SourceEvent> {
        let base = format!("https://github.com/{}", repo.full_name);
        if repo.full_name.split('/').count() != 2
            || repo.full_name.split('/').any(str::is_empty)
            || committed_url(&repo.html_url, false).as_ref() != Some(&base)
        {
            return vec![];
        }
        let mut events = Vec::new();
        events.extend(self.event(
            Source::Github,
            &repo.full_name,
            project,
            None,
            Kind::Repository,
            at,
        ));
        if let Some(pr) = pr {
            let link = format!("{base}/pull/{}", pr.number);
            if pr.number == 0 || committed_url(&pr.html_url, false).as_ref() != Some(&link) {
                return vec![];
            }
            events.extend(self.event(Source::Github, &link, project, None, Kind::PullRequest, at));
        }
        events
    }
    pub fn linear(
        &self,
        project: &str,
        issue: &LinearIssueSummary,
        at: i64,
    ) -> Option<SourceEvent> {
        if issue.team_key.is_empty()
            || !issue
                .identifier
                .starts_with(&format!("{}-", issue.team_key))
        {
            return None;
        }
        self.event(Source::Linear, &issue.id, project, None, Kind::Issue, at)
    }
}
#[cfg(test)]
mod tests;
