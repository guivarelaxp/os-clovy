//! User-defined tag roles over exclusive foreground pieces. Only the union
//! of interaction, probable reading and supervision can support focus.
use super::schedule::{self, LocalZone};
use crate::activity::timeline::stats::{ActivityReport, Coverage};
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Focus,
    Neutral,
    Distraction,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Goal {
    pub tag: String,
    pub role: Role,
    pub minimum: Option<u32>,
    pub maximum: Option<u32>,
}
impl Goal {
    pub fn valid(&self) -> bool {
        !self.tag.trim().is_empty()
            && self.tag.trim() == self.tag
            && self.tag.chars().count() <= 80
            && !self.tag.chars().any(char::is_control)
            && self.minimum.unwrap_or(0) <= self.maximum.unwrap_or(1500)
            && self.maximum.unwrap_or(0) <= 1500
    }
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    #[serde(flatten)]
    goal: Goal,
    actual_ms: i64,
    met: Option<bool>,
}
#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Hour {
    start_ms: i64,
    end_ms: i64,
    focus_ms: i64,
    covered_ms: i64,
    app_switches: usize,
    objective_switches: usize,
    interruptions: usize,
    returns: usize,
}
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusBlock {
    objective: String,
    start_ms: i64,
    end_ms: i64,
    duration_ms: i64,
    interruption_ms: i64,
    origins: BTreeSet<String>,
    #[serde(skip)]
    runs: Vec<(i64, i64)>,
}
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trends {
    pub available: bool,
    pub focus_ms: i64,
    longest_ms: i64,
    interruption_ms: i64,
    interruptions: usize,
    returns: usize,
    app_switches: usize,
    objective_switches: usize,
    goals: Vec<Progress>,
    tags: BTreeSet<String>,
    hours: Vec<Hour>,
    blocks: Vec<FocusBlock>,
}
pub fn overlap(runs: &[(i64, i64)], a: i64, b: i64) -> i64 {
    runs[runs.partition_point(|&(_, end)| end <= a)..]
        .iter()
        .take_while(|&&(start, _)| start < b)
        .map(|&(lo, hi)| (hi.min(b) - lo.max(a)).max(0))
        .sum()
}
fn bucket(hours: &mut [Hour], at: i64) -> Option<&mut Hour> {
    hours.iter_mut().find(|h| h.start_ms <= at && at < h.end_ms)
}
fn finish(out: &mut Trends, block: &mut FocusBlock) {
    let block = std::mem::take(block);
    if block.duration_ms < 25 * 60_000 {
        return;
    }
    out.focus_ms += block.duration_ms;
    out.longest_ms = out.longest_ms.max(block.duration_ms);
    for hour in &mut out.hours {
        hour.focus_ms += overlap(&block.runs, hour.start_ms, hour.end_ms);
    }
    out.blocks.push(block);
}
pub fn measure(r: &ActivityReport, goals: Vec<Goal>, windows: &[schedule::HourWindow]) -> Trends {
    let mut out = Trends {
        available: r.coverage.basic_ms > 0
            || r.foreground_ms > 0 && r.coverage.eligible_ms > 0 && !r.owned.is_empty(),
        hours: windows
            .iter()
            .map(|w| Hour {
                start_ms: w.start.timestamp_millis(),
                end_ms: w.end.timestamp_millis(),
                covered_ms: overlap(
                    &r.covered,
                    w.start.timestamp_millis(),
                    w.end.timestamp_millis(),
                ),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let roles: BTreeMap<_, _> = goals.iter().map(|g| (g.tag.as_str(), g.role)).collect();
    let mut totals = BTreeMap::<String, i64>::new();
    let mut last_app = None;
    let mut previous = None;
    let mut seen = BTreeSet::new();
    let mut block = FocusBlock::default();
    let mut interrupted = false;
    let mut last_end = 0;
    for p in r.objectives.iter().flat_map(|o| &o.pieces) {
        let (a, b) = (p.start_ms, p.end_ms);
        if last_app.replace(&p.app).is_some_and(|prev| prev != &p.app) {
            out.app_switches += 1;
            if let Some(h) = bucket(&mut out.hours, a) {
                h.app_switches += 1;
            }
        }
        let attr = &p.attribution;
        let mut focus = false;
        let mut distraction = false;
        let eligible = overlap(&r.engaged, a, b);
        for tag in attr.tags.iter().collect::<BTreeSet<_>>() {
            out.tags.insert(tag.clone());
            *totals.entry(tag.clone()).or_default() += eligible;
            match roles.get(tag.as_str()) {
                Some(Role::Focus) => focus = true,
                Some(Role::Distraction) => distraction = true,
                _ => {}
            }
        }
        let name = attr
            .objective
            .as_deref()
            .filter(|_| !p.interruption && !attr.pending);
        if let Some(name) = name {
            let change = previous.is_some_and(|prev| prev != name);
            if change {
                out.objective_switches += 1;
                if let Some(h) = bucket(&mut out.hours, a) {
                    h.objective_switches += 1;
                }
            }
            if seen.contains(name) && (change || interrupted || a > last_end) {
                out.returns += 1;
                if let Some(h) = bucket(&mut out.hours, a) {
                    h.returns += 1;
                }
            }
            previous = Some(name);
            seen.insert(name);
            interrupted = false;
        } else if previous.is_some() && !interrupted {
            interrupted = true;
            out.interruptions += 1;
            if let Some(h) = bucket(&mut out.hours, a) {
                h.interruptions += 1;
            }
        }
        if interrupted {
            out.interruption_ms += b - a;
        }
        last_end = b;
        if p.split || name.is_some_and(|n| n != block.objective) {
            finish(&mut out, &mut block);
        }
        let Some(name) = name.filter(|_| focus && !distraction) else {
            continue;
        };
        for &(lo, hi) in r.engaged[r.engaged.partition_point(|&(_, end)| end <= a)..]
            .iter()
            .take_while(|&&(lo, _)| lo < b)
        {
            let (start, end) = (lo.max(a), hi.min(b));
            if start >= end {
                continue;
            }
            if start - block.end_ms >= 120000 {
                finish(&mut out, &mut block);
            }
            if block.duration_ms == 0 {
                block.start_ms = start;
                block.objective = name.to_owned();
            } else {
                block.interruption_ms += start - block.end_ms;
            }
            block
                .origins
                .insert(format!("{:?}", attr.origin).to_lowercase());
            block.end_ms = end;
            block.duration_ms += end - start;
            block.runs.push((start, end));
        }
    }
    finish(&mut out, &mut block);
    out.goals = goals
        .into_iter()
        .map(|goal| {
            let actual_ms = totals.get(&goal.tag).copied().unwrap_or(0);
            let met = if !out.available || (goal.minimum.is_none() && goal.maximum.is_none()) {
                None
            } else {
                let within = actual_ms >= i64::from(goal.minimum.unwrap_or(0)) * 60000
                    && actual_ms <= i64::from(goal.maximum.unwrap_or(1500)) * 60000;
                let partial = r.coverage.basic != Some(1.) || r.coverage.expired_ms > 0;
                if partial
                    && ((within && goal.maximum.is_some())
                        || (!within
                            && goal
                                .minimum
                                .is_some_and(|min| actual_ms < i64::from(min) * 60000)))
                {
                    None
                } else {
                    Some(within)
                }
            };
            Progress {
                goal,
                actual_ms,
                met,
            }
        })
        .collect();
    out
}

#[derive(Debug, Default, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Measurement {
    pub version: u32,
    pub revision: i64,
    pub stale: bool,
    pub origin_expired: bool,
    pub coverage: Coverage,
    pub foreground_ms: i64,
    pub interaction_ms: i64,
    pub unclassified_ms: i64,
    pub observed_ms: i64,
    pub estimable_ms: i64,
    pub unassigned_ms: i64,
}
impl From<&ActivityReport> for Measurement {
    fn from(r: &ActivityReport) -> Self {
        use crate::activity::attribution::Confidence;
        let mut m = Self {
            version: r.version,
            origin_expired: r.origin_expired,
            revision: r.objectives.as_ref().map_or(r.revision, |o| o.revision),
            stale: r.objectives.as_ref().is_some_and(|o| o.stale),
            coverage: r.coverage.clone(),
            foreground_ms: r.foreground_ms,
            interaction_ms: r.interaction_ms,
            unclassified_ms: r.unclassified_ms,
            ..Default::default()
        };
        for p in r.objectives.iter().flat_map(|o| &o.pieces) {
            if p.attribution.pending || p.attribution.objective.is_none() {
                continue;
            }
            match p.attribution.confidence {
                Confidence::Verified => m.observed_ms += p.end_ms - p.start_ms,
                Confidence::Estimated => m.estimable_ms += p.end_ms - p.start_ms,
                _ => {}
            }
        }
        m.unassigned_ms = m.foreground_ms - m.observed_ms - m.estimable_ms;
        m
    }
}
#[derive(Debug, Copy, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Period {
    #[default]
    Day,
    Week,
    Month,
    Year,
}
pub fn ranges(period: Period, day: NaiveDate, zone: &dyn LocalZone) -> Option<[DateTime<Utc>; 3]> {
    let (start, days, months) = match period {
        Period::Day => (day, 1, 0),
        Period::Week => (
            day.checked_sub_days(Days::new(day.weekday().num_days_from_monday().into()))?,
            7,
            0,
        ),
        Period::Month => (day.with_day(1)?, 0, 1),
        Period::Year => (day.with_ordinal(1)?, 0, 12),
    };
    let a = start
        .checked_sub_days(Days::new(days))?
        .checked_sub_months(Months::new(months))?;
    let b = start
        .checked_add_days(Days::new(days))?
        .checked_add_months(Months::new(months))?;
    let bound = |d| schedule::day_bounds(zone, d).map(|v| v.0);
    Some([bound(a)?, bound(start)?, bound(b)?])
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub start_ms: i64,
    pub end_ms: i64,
    pub measurement: Measurement,
    pub focus_ms: i64,
}
#[derive(Serialize)]
pub struct Comparison {
    current: Window,
    previous: Window,
    unequal: bool,
}
impl Comparison {
    pub fn new(previous: Window, current: Window) -> Self {
        let a = &previous.measurement.coverage;
        let b = &current.measurement.coverage;
        let unequal = a.basic != b.basic
            || a.expired_ms != b.expired_ms
            || a.eligible_ms != b.eligible_ms
            || a.content != b.content;
        Self {
            previous,
            current,
            unequal,
        }
    }
}
