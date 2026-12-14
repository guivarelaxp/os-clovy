//! Installation timeline plus read-time, profile-authorized projections.
use super::*;

pub(super) fn descriptors() -> Vec<Value> {
    [
        (GET_CAPTURE_HEALTH,"Read capture health, gaps and coverage by source."),
        (GET_ACTIVITY_REPORT,"Read activity totals once, then page through sessions, gaps, events or tags. Filters intersect attributed foreground."),
        (GET_PROJECT_HISTORY,"Read minimized project facts and authorized evidence references."),
        (GET_ACTIVITY_EVIDENCE,"Resolve an authorized fact reference in its original period and profile."),
        (GET_FOCUS_PATTERNS,"Read eligible focus blocks, tag goals and hourly distribution."),
        (GET_CONTEXT_SWITCHES,"Distinguish app switches, objective switches, interruptions and returns."),
        (GET_AGENT_PRODUCTIVITY,"Read verified execution and waiting, interventions, approvals and results by source."),
        (GET_REWORK_ANALYSIS,"Read repeated attempts separately from evidenced item reopens."),
        (GET_BEHAVIOR_TRENDS,"Compare activity and coverage to the preceding period."),
    ].into_iter().map(|(name,description)|{
        let mut schema=range_schema();
        let props=&mut schema["properties"];
        props["timeZone"]=json!({"type":"string","description":"IANA time zone. Defaults to the installation zone."});
        if name==GET_ACTIVITY_EVIDENCE {
            props["reference"]=json!({"type":"string"});
            schema["required"]=json!(["reference"]);
        }else{
            props["cursor"]=json!({"type":"string","description":"Repeat all arguments with nextCursor on the same connection."});
        }
        if name==GET_ACTIVITY_REPORT {
            schema["properties"]["view"]=json!({"type":"string","enum":["report","events","sessions","tags"],"default":"report"});
        }
        if matches!(name,GET_ACTIVITY_REPORT|GET_PROJECT_HISTORY|GET_ACTIVITY_EVIDENCE) {
            for field in ["app","project","tag"]{
                schema["properties"][field]=json!({"type":"string","minLength":1,"maxLength":512});
            }
        }
        read_only(name,description,schema)
    }).collect()
}

use crate::activity::{
    attribution::opaque,
    rules,
    settings::Layer,
    sources::{Kind, Scope, SourceEvent},
    store::parse_time,
    timeline::{self, stats::ActivityReport, TimelineView},
};
use crate::day_intelligence::{db, history, schedule, summary, trends};
use chrono::{NaiveDateTime, TimeZone};
use std::collections::{BTreeMap, BTreeSet, HashMap};

struct Zone(Option<chrono_tz::Tz>);
impl LocalZone for Zone {
    fn local(&self, at: DateTime<Utc>) -> NaiveDateTime {
        match self.0 {
            Some(zone) => at.with_timezone(&zone).naive_local(),
            None => SystemZone.local(at),
        }
    }
    fn instant(&self, at: NaiveDateTime) -> Option<DateTime<Utc>> {
        match self.0 {
            Some(zone) => zone.from_local_datetime(&at).earliest().map(|d| d.to_utc()),
            None => SystemZone.instant(at),
        }
    }
}
impl Zone {
    fn resolve(args: &Value) -> Result<Self, AppError> {
        if let Some(name) = args.get("timeZone").and_then(Value::as_str) {
            return name
                .parse()
                .map(|z| Self(Some(z)))
                .map_err(|_| invalid("Expected an IANA time zone."));
        }
        Ok(Self(
            crate::mcp_server::protocol::local_time_zone_name().and_then(|s| s.parse().ok()),
        ))
    }
    fn format(&self, at: DateTime<Utc>) -> String {
        self.0
            .map_or_else(|| local_at(at), |z| at.with_timezone(&z).to_rfc3339())
    }
    fn gap(&self, gap: &timeline::db::TimelineGapDto) -> Value {
        let mut value = gap_json(gap);
        for (key, time) in [("startedAt", &gap.started_at), ("endedAt", &gap.ended_at)] {
            if let Some(at) = parse_time(time) {
                value[key] = json!(self.format(at));
            }
        }
        value
    }
    fn hours(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<schedule::HourWindow> {
        let mut day = self.local(from).date();
        let mut hours = vec![];
        while day <= self.local(to).date() {
            for mut h in schedule::hours_of_day(self, day) {
                h.start = h.start.max(from);
                h.end = h.end.min(to);
                if h.end > h.start {
                    hours.push(h);
                }
            }
            let Some(next) = day.succ_opt() else { break };
            day = next;
        }
        hours
    }
}

fn unavailable<T>(_: T) -> AppError {
    AppError::new(
        "activity_read_failed",
        "Activity is unavailable. Restart the query.",
    )
}

struct Period<'a> {
    store: &'a ActivityStore,
    settings: &'a ActivitySettings,
    data: &'a McpData,
    zone: Zone,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    scope: Scope,
    bindings: &'a [(i64, SourceEvent)],
}

impl Period<'_> {
    async fn view(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        page: &Page,
    ) -> Result<TimelineView, AppError> {
        let meetings = timeline::recorded_meetings(
            &self.data.notes,
            &self.data.profile,
            from.max(self.settings.detail_floor(page.now)),
            page.now,
        )
        .await;
        let mut view = timeline::base_layer(
            self.store,
            self.settings,
            (from, to),
            page.now,
            &meetings,
            Layer::Structured,
            page.cut,
        )
        .await
        .map_err(unavailable)?;
        rules::project(
            self.store,
            self.settings,
            &mut view,
            false,
            &self.scope,
            self.bindings,
        )
        .await
        .map_err(unavailable)?;
        let r = &mut view.report;
        if let Some(zone) = &self.zone.0 {
            let c = &mut r.coverage;
            (c.recorded_days, c.partial_days) =
                stats::days(c.from_ms, c.to_ms, zone, &r.eligible, &r.covered);
        }
        Ok(view)
    }

    async fn dictations(&self, page: &mut Page) -> Result<Value, AppError> {
        let mut tx = self.data.notes.begin().await.map_err(unavailable)?;
        let window = dictation_window(&mut tx, &self.data.profile, self.data.now)
            .await
            .map_err(unavailable)?;
        let floor = parse_time(&window.available_from).ok_or_else(pages::restart)?;
        let to = self.to.min(page.now);
        let cut = match page.dictation_cut {
            Some(cut) => cut,
            None => {
                let cut = sqlx::query_scalar::query_scalar(
                    "SELECT coalesce(max(rowid),0) FROM dictation_history WHERE profile=?",
                )
                .bind(&self.data.profile)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                page.dictation_cut = Some(cut);
                cut
            }
        };
        // No text or identifiers cross the partition. A take is a point and
        // can never extend an interval of valid screen evidence.
        let times:Vec<String>=sqlx::query_scalar::query_scalar("SELECT created_at FROM dictation_history WHERE profile=? AND rowid<=? AND julianday(created_at)>=julianday(?) AND julianday(created_at)<julianday(?)")
            .bind(&self.data.profile).bind(cut).bind(self.from.max(floor).to_rfc3339()).bind(to.to_rfc3339())
            .fetch_all(&mut *tx).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        let dates: BTreeSet<_> = times
            .iter()
            .filter_map(|at| parse_time(at))
            .map(|at| self.zone.local(at).date())
            .collect();
        Ok(
            json!({"state":if floor>=to{"expired"}else if floor>self.from{"partial"}else{"measured"},
            "count":times.len(),"recordedDays":dates.len(),"availableFrom":window.available_from,"retentionDays":window.retention_days}),
        )
    }

    async fn history(
        &self,
        r: &ActivityReport,
        now: DateTime<Utc>,
    ) -> Result<Vec<history::ProjectHistory>, AppError> {
        history::Window {
            store: self.store,
            settings: self.settings,
            scope: &self.scope,
            from: self.from,
            to: self.to,
            now,
        }
        .project(r, false)
        .await
        .map_err(unavailable)
    }
}

fn screen_state(r: &ActivityReport) -> &'static str {
    let c = &r.coverage;
    if c.reason == Some("expired") {
        "expired"
    } else if c.eligible_ms == 0 {
        "notApplicable"
    } else if c.failure_ms > 0 && c.basic_ms == 0 {
        "failure"
    } else if c.basic_ms == 0 && r.foreground_ms == 0 {
        "unavailable"
    } else if c.basic_ms < c.eligible_ms || c.expired_ms > 0 || r.origin_expired {
        "partial"
    } else {
        "measured"
    }
}

fn metadata(period: &Period<'_>, view: &TimelineView, dictations: Value) -> Value {
    let r = &view.report;
    let screen = screen_state(r);
    let mut limitations = vec![];
    if screen != "measured" {
        limitations.push(screen);
    }
    if r.origin_expired || r.coverage.expired_ms > 0 {
        limitations.push("originExpired");
    }
    if r.coverage.failure_ms > 0 {
        limitations.push("captureFailure");
    }
    if r.coverage.unknown_ms > 0 {
        limitations.push("unknownIntervals");
    }
    if dictations["state"] != "measured" {
        limitations.push("dictationRetention");
    }
    if !period.scope.unavailable().is_empty() {
        limitations.push("externalSourcesUnavailable");
    }
    if r.events.is_empty() {
        limitations.push("noVerifiedAgentEvents");
    }
    let revision = r.objectives.as_ref().map_or(0, |o| o.revision);
    json!({
        "from":period.zone.format(period.from),"to":period.zone.format(period.to),
        "timeZone":period.zone.0.map_or("local",|z|z.name()),
        "revision":revision,"version":r.version,"originExpired":r.origin_expired,
        "coverage":r.coverage,
        "sources":{"screen":{"scope":"installation","state":screen},
            "trace":{"scope":"installation","importedOnlyMs":r.coverage.imported_only_ms,"interaction":false},"dictations":dictations,
            "unavailable":period.scope.unavailable()},
        "limitations":limitations,
    })
}

fn no_evidence() -> Value {
    json!({"state":"unavailable"})
}

pub(super) async fn read(
    ctx: &ToolCtx<'_>,
    store: &ActivityStore,
    settings: &ActivitySettings,
    name: &str,
    args: &Value,
    mut page: Page,
) -> Result<Value, AppError> {
    let data = ctx.data;
    for field in ["from", "to", "app", "project", "tag"] {
        if args
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(invalid("Period bounds and filters cannot be blank."));
        }
    }
    let zone = Zone::resolve(args)?;
    let (from, to) = range(args, &zone, page.now)?;
    let local = Scope::new(&data.profile);
    let (scope, bindings) = match &data.activity {
        ActivityAccess::Linked {
            scope, bindings, ..
        } if scope.owner() == local.owner() => (scope.clone(), bindings.as_slice()),
        _ => (local, &[][..]),
    };
    let period = Period {
        store,
        settings,
        data,
        zone,
        from,
        to,
        scope,
        bindings,
    };
    let mut view = Box::pin(period.view(from, to, &page)).await?;
    let dictations = period.dictations(&mut page).await?;
    let mut value = metadata(&period, &view, dictations);
    let r = &view.report;
    let mut arrays = vec![];
    match name {
        GET_ACTIVITY_REPORT => {
            activity(&mut value, &mut view, args, &period);
            arrays.extend([
                ("/sessions", 300),
                ("/gaps", 300),
                ("/events", 300),
                ("/tags", 300),
            ]);
        }
        GET_CAPTURE_HEALTH => {
            use tauri::Manager;
            value["state"] = json!(screen_state(r));
            value["gaps"] = json!(view
                .gaps
                .iter()
                .map(|gap| period.zone.gap(gap))
                .collect::<Vec<_>>());
            if let Some(shared) = ctx
                .app
                .and_then(|app| app.try_state::<crate::activity::ActivityState>())
                .and_then(|s| s.shared())
            {
                value["current"] = json!(shared.health());
            }
            let c = &r.coverage;
            let rows=query("SELECT id,start_ms,end_ms,reason,level,content,reduced FROM capture_intervals WHERE source='local' AND id<=? AND end_ms>? AND start_ms<? ORDER BY start_ms,id")
                .bind(page.cut.capture).bind(c.from_ms).bind(c.to_ms).fetch_all(store.pool()).await.map_err(unavailable)?;
            let intervals=rows.iter().map(|row|json!({"id":row.get::<i64,_>(0),"startMs":row.get::<i64,_>(1).max(c.from_ms),
                "endMs":row.get::<i64,_>(2).min(c.to_ms),"reason":row.get::<String,_>(3),"level":row.get::<Option<String>,_>(4),
                "content":row.get::<bool,_>(5),"reduced":row.get::<bool,_>(6)})).collect::<Vec<_>>();
            value["intervals"] = json!(intervals);
            arrays.extend([("/intervals", 300), ("/gaps", 300)]);
        }
        GET_PROJECT_HISTORY | GET_ACTIVITY_EVIDENCE => {
            // A history project can also be its opaque, profile-specific key.
            // Resolve that predicate after the history projection.
            let mut filters = args.clone();
            filters.as_object_mut().unwrap().remove("project");
            let filtered = select(&mut view, &filters);
            let mut projects = Box::pin(period.history(&view.report, page.now)).await?;
            let mut facts = vec![];
            let mut summaries = vec![];
            for project in &mut projects {
                if optional_text(args, "project")
                    .is_some_and(|p| project.name.as_deref() != Some(p) && project.project != p)
                {
                    continue;
                }
                for fact in std::mem::take(&mut project.facts) {
                    if filtered && fact.origin_expired {
                        continue;
                    }
                    facts.push(fact);
                }
                let mut record = json!(project);
                record.as_object_mut().unwrap().remove("facts");
                summaries.push(record);
            }
            facts.sort_by(|a, b| (a.start_ms, &a.reference).cmp(&(b.start_ms, &b.reference)));
            if name == GET_ACTIVITY_EVIDENCE {
                let reference = args["reference"].as_str().unwrap_or_default();
                let Some(fact) = facts
                    .iter()
                    .find(|f| !f.origin_expired && f.reference == reference)
                else {
                    return Ok(no_evidence());
                };
                value["evidence"] = json!(fact);
                value["evidence"]["source"] = json!(fact.source);
            } else {
                value["projects"] = json!(summaries);
                value["facts"] = json!(facts);
                arrays.extend([("/facts", 300), ("/projects", 300)]);
            }
        }
        GET_FOCUS_PATTERNS | GET_CONTEXT_SWITCHES | GET_BEHAVIOR_TRENDS => {
            let goals = db::goals(store, &opaque("review-profile", &data.profile))
                .await
                .map_err(unavailable)?;
            if name == GET_BEHAVIOR_TRENDS {
                let start = from
                    .checked_sub_signed(to - from)
                    .ok_or_else(|| invalid("Previous period is out of range."))?;
                let previous = Box::pin(period.view(start, from, &page)).await?;
                let window =
                    |a: DateTime<Utc>, b: DateTime<Utc>, report: &ActivityReport| trends::Window {
                        start_ms: a.timestamp_millis(),
                        end_ms: b.timestamp_millis(),
                        measurement: report.into(),
                        focus_ms: trends::measure(report, goals.clone(), &[]).focus_ms,
                    };
                value["comparison"] = json!(trends::Comparison::new(
                    window(start, from, &previous.report),
                    window(from, to, r)
                ));
            } else {
                let hours = period.zone.hours(
                    from.max(settings.floor(Layer::Structured, page.now)),
                    to.min(page.now),
                );
                let measured = trends::measure(r, goals, &hours);
                value
                    .as_object_mut()
                    .unwrap()
                    .extend(json!(measured).as_object().unwrap().clone());
                arrays.extend([
                    ("/hours", 300),
                    ("/blocks", 300),
                    ("/goals", 300),
                    ("/tags", 300),
                ]);
            }
        }
        GET_AGENT_PRODUCTIVITY | GET_REWORK_ANALYSIS => {
            outcomes(&mut value, r, &period.scope);
            arrays.extend([("/agents", 300), ("/evidence", 300)]);
        }
        _ => return Err(invalid("Unknown activity query.")),
    }
    page.finish(value, &arrays)
}

// Filter the already exclusive pieces, not overlapping application envelopes.
// Coverage remains a property of capture over the requested period.
fn select(view: &mut TimelineView, args: &Value) -> bool {
    let app = optional_text(args, "app");
    let project = optional_text(args, "project");
    let tag = optional_text(args, "tag");
    if app.is_none() && project.is_none() && tag.is_none() {
        return false;
    }
    let r = &mut view.report;
    let apps: HashMap<_, _> = view.sessions.iter().map(|s| (s.id, s)).collect();
    r.owned.clear();
    if let Some(o) = r.objectives.as_mut() {
        o.pieces.retain(|p| {
            let a = &p.attribution;
            app.map_or(true, |name| {
                apps.get(&p.session_id)
                    .is_some_and(|s| s.app_name == name || s.bundle_id.as_deref() == Some(name))
            }) && project.map_or(true, |label| {
                !p.interruption && !a.pending && a.objective.as_deref() == Some(label)
            }) && tag.map_or(true, |label| a.tags.iter().any(|s| s == label))
        });
        r.owned.extend(
            o.pieces
                .iter()
                .map(|p| (p.session_id, p.start_ms, p.end_ms)),
        );
    }
    let ids: BTreeSet<_> = r.owned.iter().map(|p| p.0).collect();
    view.sessions.retain(|s| ids.contains(&s.id));
    let spans = stats::union(r.owned.iter().map(|&(_, a, b)| (a, b)).collect());
    let sum = |runs: &[(i64, i64)]| {
        spans
            .iter()
            .map(|&(a, b)| trends::overlap(runs, a, b))
            .sum::<i64>()
    };
    r.foreground_ms = spans.iter().map(|&(a, b)| b - a).sum();
    r.interaction_ms = sum(&r.interactions);
    r.reading_ms = sum(&r.reading);
    r.supervision_ms = sum(&r.supervision);
    r.estimated_focus_ms = r.reading_ms + r.supervision_ms;
    let meetings = stats::union(
        r.parallel
            .iter()
            .filter(|p| p.signal == "meeting")
            .map(|p| (p.start_ms, p.end_ms))
            .collect(),
    );
    r.meeting_ms = sum(&meetings);
    let known = stats::union([meetings, r.engaged.clone()].concat());
    r.unclassified_ms = r.foreground_ms - sum(&known);
    r.events
        .retain(|e| spans.iter().any(|&(a, b)| (a..b).contains(&e.at)));
    true
}

fn activity(value: &mut Value, view: &mut TimelineView, args: &Value, period: &Period<'_>) {
    let zone = &period.zone;
    // Pair first so a filter cannot turn a wait into a longer execution.
    let mut runs = summary::execution_intervals(&view.report, &period.scope);
    let filtered = select(view, args);
    let r = &view.report;
    if filtered {
        let selected = stats::union(r.owned.iter().map(|&(_, a, b)| (a, b)).collect());
        runs = stats::intersect(&runs, &selected);
    }
    let agent_ms = (!runs.is_empty())
        .then(|| runs.iter().map(|(a, b)| b - a).sum::<i64>())
        .or(r.agent_ms);
    let mode = args["view"].as_str().unwrap_or("report");
    value["view"] = json!(mode);
    value["totals"] = json!({"foregroundMs":r.foreground_ms,"focusedMs":r.foreground_ms,"interactionMs":r.interaction_ms,
        "estimatedFocusMs":r.estimated_focus_ms,"readingMs":r.reading_ms,"supervisionMs":r.supervision_ms,
        "agentMs":agent_ms,"meetingMs":r.meeting_ms,"unclassifiedMs":r.unclassified_ms,
        "idleMs":r.stats.idle_ms,"awayMs":r.stats.away_ms});
    let apps: HashMap<_, _> = view
        .sessions
        .iter()
        .map(|s| (s.id, s.app_name.as_str()))
        .collect();
    let pieces = r.objectives.iter().flat_map(|o| &o.pieces);
    match mode {
        "events" => {
            let rows:Vec<_>=pieces.map(|p|json!({"sessionId":p.session_id,"startMs":p.start_ms,"endMs":p.end_ms,
                "app":apps.get(&p.session_id),"project":p.attribution.objective,"tags":p.attribution.tags,
                "origin":p.attribution.origin,"confidence":p.attribution.confidence,"interruption":p.interruption})).collect();
            value["totalEvents"] = json!(rows.len());
            value["events"] = json!(rows);
        }
        "tags" => {
            let mut tags = BTreeMap::<&str, i64>::new();
            for p in pieces {
                for tag in &p.attribution.tags {
                    *tags.entry(tag).or_default() += p.end_ms - p.start_ms;
                }
            }
            value["totalTags"] = json!(tags.len());
            value["tags"] = json!(tags
                .into_iter()
                .map(|(tag, ms)| json!({"tag":tag,"foregroundMs":ms}))
                .collect::<Vec<_>>());
        }
        _ => {
            let mut times = HashMap::<i64, i64>::new();
            let mut labels = HashMap::<i64, (BTreeSet<&str>, BTreeSet<&str>)>::new();
            for p in pieces {
                let entry = labels.entry(p.session_id).or_default();
                if let Some(project) = &p.attribution.objective {
                    entry.0.insert(project);
                }
                entry
                    .1
                    .extend(p.attribution.tags.iter().map(String::as_str));
            }
            for &(id, a, b) in &r.owned {
                *times.entry(id).or_default() += b - a;
            }
            let rows:Vec<_>=view.sessions.iter().map(|s|{
                let (projects,tags)=labels.remove(&s.id).unwrap_or_default();
                json!({"id":s.id,"app":s.app_name,"startedAt":parse_time(&s.started_at).map(|t|zone.format(t)),
                    "endedAt":parse_time(&s.ended_at).map(|t|zone.format(t)),"category":s.category,"active":s.active,
                    "foregroundMs":times.get(&s.id).copied().unwrap_or_default(),"projects":projects,"tags":tags})
            }).collect();
            value["sessions"] = json!(rows);
            value["totalSessions"] = json!(rows.len());
            if mode == "report" {
                value["gaps"] = json!(view
                    .gaps
                    .iter()
                    .map(|gap| zone.gap(gap))
                    .collect::<Vec<_>>());
                value["totalGaps"] = json!(view.gaps.len());
                if !filtered {
                    value["stats"] = json!(r.stats);
                }
            }
        }
    }
}

fn outcomes(value: &mut Value, report: &ActivityReport, scope: &Scope) {
    let mut sources = BTreeMap::<_, Vec<_>>::new();
    let mut attempts = BTreeSet::new();
    let mut items = BTreeSet::new();
    let mut repetitions = 0;
    let mut reopened = 0;
    let mut evidence = Vec::new();
    for e in scope.reconcile(&report.events) {
        let item = (e.source, e.project_ref.clone(), e.external_ref.clone());
        let signal = match e.kind {
            Kind::Run
                if attempts.insert((item.clone(), e.run_ref.clone())) && !items.insert(item) =>
            {
                repetitions += 1;
                Some("repetition")
            }
            Kind::Reopened => {
                reopened += 1;
                Some("reopened")
            }
            _ => None,
        };
        if let Some(kind) = signal {
            evidence
                .push(json!({"kind":kind,"source":e.source,"startMs":e.at,"certainty":"observed"}));
        }
        sources.entry(e.source).or_default().push(e);
    }
    let mut agents = Vec::new();
    for (source, events) in sources {
        let subset = ActivityReport {
            events,
            ..Default::default()
        };
        for project in summary::projects(&subset, scope) {
            let mut row = json!(project);
            row["agent"] = json!(source);
            row["approvals"] = row["interventions"].clone();
            row["validationDenominator"] = row["completed"].clone();
            agents.push(row);
        }
    }
    value["state"] = json!(if agents.is_empty() {
        "unavailable"
    } else {
        "observed"
    });
    value["reopened"] = json!((!agents.is_empty()).then_some(reopened));
    value["repetitions"] = json!((!agents.is_empty()).then_some(repetitions));
    value["agents"] = json!(agents);
    value["evidence"] = json!(evidence);
}
