//! Versioned interval report and compatibility session statistics.
use chrono::{DateTime, Utc};
use serde::Serialize;

use super::builder::GapKind;
use super::categorize::Category;
use super::db::{TimelineGapDto, TimelineSessionDto};
use crate::activity::store::parse_time;

const TOP_APPS: usize = 5;

/// Time in one app. Apps are told apart by bundle id, so two apps with the
/// same name stay two rows; the name groups only sessions without an id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppTime {
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub duration_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryTime {
    pub category: Category,
    pub duration_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineStatsDto {
    pub focused_ms: i64,
    pub idle_ms: i64,
    pub away_ms: i64,
    pub top_apps: Vec<AppTime>,
    pub categories: Vec<CategoryTime>,
}

pub(crate) fn clipped_ms(start: &str, end: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> i64 {
    match (parse_time(start), parse_time(end)) {
        (Some(start), Some(end)) => (end.min(to) - start.max(from)).num_milliseconds().max(0),
        _ => 0,
    }
}

fn add_to<K: PartialEq>(totals: &mut Vec<(K, i64)>, key: K, ms: i64) {
    match totals.iter_mut().find(|(existing, _)| *existing == key) {
        Some((_, total)) => *total += ms,
        None => totals.push((key, ms)),
    }
}

/// UTC milliseconds. All set operations take sorted, disjoint half-open runs.
pub(super) type Span = (i64, i64);
type Runs = Vec<Span>;
pub(crate) fn union(mut spans: Runs) -> Runs {
    spans.sort_unstable();
    let mut result: Runs = Vec::new();
    for (a, b) in spans {
        if a >= b {
            continue;
        }
        if let Some(last) = result.last_mut().filter(|last| last.1 >= a) {
            last.1 = last.1.max(b);
        } else {
            result.push((a, b));
        }
    }
    result
}
pub(crate) fn subtract(source: &[Span], mask: &[Span]) -> Runs {
    let mut out = vec![];
    for &(mut a, b) in source {
        for &(lo, hi) in &mask[mask.partition_point(|s| s.1 <= a)..] {
            if lo >= b {
                break;
            }
            if lo > a {
                out.push((a, lo));
            }
            a = a.max(hi);
            if a >= b {
                break;
            }
        }
        if a < b {
            out.push((a, b));
        }
    }
    out
}
pub(crate) fn intersect(source: &[Span], mask: &[Span]) -> Runs {
    subtract(source, &subtract(source, mask))
}
fn total(runs: &[Span]) -> i64 {
    runs.iter().map(|(a, b)| b - a).sum()
}
pub(super) fn span(start: &str, end: &str) -> Option<Span> {
    Some((
        parse_time(start)?.timestamp_millis(),
        parse_time(end)?.timestamp_millis(),
    ))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelInterval {
    pub start_ms: i64,
    pub end_ms: i64,
    pub app_name: String,
    pub signal: String,
    pub state: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub from_ms: i64,
    pub to_ms: i64,
    pub eligible_ms: i64,
    pub excluded_ms: i64,
    pub expired_ms: i64,
    pub paused_ms: i64,
    pub failure_ms: i64,
    pub unknown_ms: i64,
    pub basic_ms: i64,
    pub contextual_ms: i64,
    pub content_ms: i64,
    pub imported_ms: i64,
    pub imported_only_ms: i64,
    pub basic: Option<f64>,
    pub contextual: Option<f64>,
    pub content: Option<f64>,
    pub combined: Option<f64>,
    pub reason: Option<&'static str>,
    pub recorded_days: u32,
    pub partial_days: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityReport {
    pub origin_expired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub objectives: Option<super::blocks::Objectives>,
    #[serde(skip)]
    pub(crate) events: Vec<crate::activity::sources::SourceEvent>,
    #[serde(skip)]
    pub(crate) interactions: Vec<(i64, i64)>,
    #[serde(skip)]
    pub(crate) engaged: Vec<(i64, i64)>,
    #[serde(skip)]
    pub(crate) eligible: Vec<(i64, i64)>,
    #[serde(skip)]
    pub(crate) reading: Vec<(i64, i64)>,
    #[serde(skip)]
    pub(crate) supervision: Vec<(i64, i64)>,
    #[serde(skip)]
    pub(crate) covered: Vec<(i64, i64)>,
    #[serde(skip)]
    pub(crate) owned: Vec<(i64, i64, i64)>,
    pub version: u32,
    pub revision: i64,
    #[serde(flatten)]
    pub stats: TimelineStatsDto,
    pub foreground_ms: i64,
    pub interaction_ms: i64,
    pub estimated_focus_ms: i64,
    pub reading_ms: i64,
    pub supervision_ms: i64,
    pub meeting_ms: i64,
    pub agent_ms: Option<i64>,
    pub unclassified_ms: i64,
    pub coverage: Coverage,
    pub parallel: Vec<ParallelInterval>,
    pub documents: std::collections::BTreeMap<i64, String>,
}

#[derive(Default)]
pub(super) struct Evidence {
    pub minimized: Runs,
    pub excluded: Runs,
    pub pauses: Runs,
    pub failures: Runs,
    pub local: Runs,
    pub contextual: Runs,
    pub content: Runs,
    pub imported: Runs,
    pub interaction: Runs,
    pub reading: Runs,
    pub supervision: Runs,
    pub meetings: Runs,
    pub agents: Runs,
    pub parallel: Vec<ParallelInterval>,
    pub documents: std::collections::BTreeMap<i64, String>,
}
pub(super) struct Scope<'a> {
    pub sessions: &'a [TimelineSessionDto],
    pub gaps: &'a [TimelineGapDto],
    pub evidence: &'a Evidence,
    pub now: DateTime<Utc>,
    pub floor: DateTime<Utc>,
}

pub(crate) fn days<T: chrono::TimeZone>(
    from: i64,
    to: i64,
    zone: &T,
    eligible: &[Span],
    covered: &[Span],
) -> (u32, u32) {
    let (mut recorded, mut partial) = (0, 0);
    let mut cursor = from;
    while cursor < to {
        let Some(at) = DateTime::from_timestamp_millis(cursor) else {
            break;
        };
        let Some(next) = at.with_timezone(zone).date_naive().succ_opt() else {
            break;
        };
        // The first representable instant can be later than midnight.
        let end = (0..=1440)
            .find_map(|minute| {
                zone.from_local_datetime(
                    &(next.and_time(chrono::NaiveTime::MIN) + chrono::Duration::minutes(minute)),
                )
                .earliest()
            })
            .map_or(to, |date| date.timestamp_millis().min(to));
        if end <= cursor {
            break;
        }
        let window = [(cursor, end)];
        let observed = total(&intersect(&window, covered));
        if observed > 0 {
            recorded += 1;
            if observed < total(&intersect(&window, eligible)) {
                partial += 1;
            }
        }
        cursor = end;
    }
    (recorded, partial)
}

fn coverage(range: Span, cut: i64, e: &Evidence, excluded: Runs) -> (Coverage, Runs) {
    let (from, to) = range;
    let start = cut.min(to).max(from);
    let window = union(vec![(start, to)]);
    let eligible = subtract(&window, &union(excluded));
    let denominator = total(&eligible);
    let valid = |runs: &Runs| intersect(&eligible, &union(runs.clone()));
    let local = valid(&e.local);
    let contextual = intersect(&local, &union(e.contextual.clone()));
    let content = intersect(&local, &union(e.content.clone()));
    let imported = valid(&e.imported);
    let imported_only = subtract(&imported, &local);
    let combined = union([local.clone(), imported_only.clone()].concat());
    let failures = subtract(&valid(&e.failures), &local);
    let pct = |runs: &Runs| (denominator > 0).then(|| total(runs) as f64 / denominator as f64);
    let (recorded_days, partial_days) = days(start, to, &chrono::Local, &eligible, &combined);
    (
        Coverage {
            from_ms: start,
            to_ms: to,
            eligible_ms: denominator,
            excluded_ms: total(&window) - denominator,
            expired_ms: start - from,
            paused_ms: total(&intersect(&window, &union(e.pauses.clone()))),
            failure_ms: total(&failures),
            unknown_ms: denominator - total(&local) - total(&failures),
            basic_ms: total(&local),
            contextual_ms: total(&contextual),
            content_ms: total(&content),
            imported_ms: total(&imported),
            imported_only_ms: total(&imported_only),
            basic: pct(&local),
            contextual: pct(&contextual),
            content: pct(&content),
            combined: pct(&combined),
            reason: (denominator == 0).then_some(if start == to && start > from {
                "expired"
            } else {
                "noEligibleTime"
            }),
            recorded_days,
            partial_days,
        },
        eligible,
    )
}

/// Sole ownership of clock time. Earlier foreground sessions own a tie after
/// a wall-clock rewind. This also keeps app and category sums reconcilable.
pub(super) fn aggregate(
    range: super::db::Interval,
    scope: Scope<'_>,
    revision: i64,
) -> ActivityReport {
    let Scope {
        sessions,
        gaps,
        evidence: e,
        now,
        floor,
    } = scope;
    let from = range.0.timestamp_millis();
    let to = range.1.min(now).timestamp_millis().max(from);
    let start = from.max(floor.timestamp_millis()).min(to);
    let window = union(vec![(start, to)]);
    let mut excluded = e.excluded.clone();
    let mut away = vec![];
    let mut idle = vec![];
    let mut breaks = vec![];
    for gap in gaps {
        let Some(run) = span(&gap.started_at, &gap.ended_at) else {
            continue;
        };
        breaks.push(run);
        match gap.kind {
            GapKind::Sleep | GapKind::Locked => {
                away.push(run);
                excluded.push(run);
            }
            GapKind::Idle => idle.push(run),
            GapKind::Excluded | GapKind::Off => excluded.push(run),
            GapKind::Paused
                if gap.pause_reason != Some(crate::activity::store::PauseReason::LowDisk) =>
            {
                excluded.push(run)
            }
            _ => {}
        }
    }
    let (coverage, eligible) = coverage((from, to), floor.timestamp_millis(), e, excluded);
    let available = subtract(&eligible, &union(breaks));
    let mut stats = TimelineStatsDto {
        away_ms: total(&intersect(&window, &union(away))),
        idle_ms: total(&intersect(&eligible, &union(idle))),
        ..Default::default()
    };
    let mut owned = vec![];
    let mut foreground = vec![];
    let mut apps: Vec<AppTime> = Vec::new();
    let mut categories: Vec<(Category, i64)> = Vec::new();
    let mut ordered: Vec<_> = sessions
        .iter()
        .filter_map(|s| Some((span(&s.started_at, &s.ended_at)?, s)))
        .collect();
    ordered.sort_by_key(|((a, _), s)| (*a, s.id));
    let mut previous = start;
    for ((a, b), session) in ordered {
        if b <= previous || b <= a {
            continue;
        }
        let runs = intersect(&[(a.max(previous), b)], &available);
        previous = b;
        let ms = total(&runs);
        if ms == 0 {
            continue;
        }
        owned.extend(runs.iter().map(|&(a, b)| (session.id, a, b)));
        foreground.extend(runs);
        stats.focused_ms += ms;
        let same_app = |app: &&mut AppTime| match (&app.bundle_id, &session.bundle_id) {
            (Some(known), Some(bundle)) => known == bundle,
            (None, None) => app.app_name == session.app_name,
            _ => false,
        };
        match apps.iter_mut().find(same_app) {
            Some(app) => app.duration_ms += ms,
            None => apps.push(AppTime {
                app_name: session.app_name.clone(),
                bundle_id: session.bundle_id.clone(),
                duration_ms: ms,
            }),
        }
        add_to(&mut categories, session.category, ms);
    }
    apps.sort_by(|a, b| {
        b.duration_ms
            .cmp(&a.duration_ms)
            .then_with(|| a.app_name.cmp(&b.app_name))
            .then_with(|| a.bundle_id.cmp(&b.bundle_id))
    });
    apps.truncate(TOP_APPS);
    stats.top_apps = apps;
    categories.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    stats.categories = categories
        .into_iter()
        .map(|(category, duration_ms)| CategoryTime {
            category,
            duration_ms,
        })
        .collect();
    let minimized = intersect(&available, &union(e.minimized.clone()));
    let origin_expired = !minimized.is_empty();
    foreground.extend(minimized);
    let foreground = union(foreground);
    stats.focused_ms = total(&foreground);
    let interaction = intersect(&foreground, &union(e.interaction.clone()));
    let remaining = subtract(&foreground, &interaction);
    let meetings = intersect(&eligible, &union(e.meetings.clone()));
    let agents = intersect(&window, &union(e.agents.clone()));
    let remaining = subtract(&remaining, &meetings);
    let supervision = intersect(&remaining, &union(e.supervision.clone()));
    let remaining = subtract(&remaining, &supervision);
    let reading = intersect(&remaining, &union(e.reading.clone()));
    let unclassified_ms = total(&remaining) - total(&reading);
    let mut parallel = Vec::new();
    for item in &e.parallel {
        if item.start_ms == item.end_ms
            && eligible
                .iter()
                .any(|&(lo, hi)| (lo..hi).contains(&item.start_ms))
        {
            parallel.push(item.clone());
        }
        for (a, b) in intersect(&union(vec![(item.start_ms, item.end_ms)]), &eligible) {
            parallel.push(ParallelInterval {
                start_ms: a,
                end_ms: b,
                ..item.clone()
            });
        }
    }
    for (signal, runs) in [("meeting", &meetings), ("agent", &agents)] {
        for &(a, b) in runs {
            parallel.push(ParallelInterval {
                start_ms: a,
                end_ms: b,
                signal: signal.into(),
                state: "active".into(),
                app_name: String::new(),
            });
        }
    }
    parallel.sort_by_key(|p| p.start_ms);
    ActivityReport {
        origin_expired,
        objectives: None,
        engaged: union([interaction.clone(), reading.clone(), supervision.clone()].concat()),
        events: vec![],
        interactions: interaction.clone(),
        covered: intersect(
            &eligible,
            &union([e.local.clone(), e.imported.clone()].concat()),
        ),
        eligible,
        reading: reading.clone(),
        supervision: supervision.clone(),
        owned,
        version: 2,
        revision,
        foreground_ms: stats.focused_ms,
        stats,
        interaction_ms: total(&interaction),
        estimated_focus_ms: total(&reading) + total(&supervision),
        reading_ms: total(&reading),
        supervision_ms: total(&supervision),
        meeting_ms: total(&meetings),
        agent_ms: (!agents.is_empty()).then(|| total(&agents)),
        unclassified_ms,
        coverage,
        parallel,
        documents: e.documents.clone(),
    }
}

/// Compatibility projection for consumers asking only for session statistics.
#[cfg(test)]
pub fn day_stats(
    sessions: &[TimelineSessionDto],
    gaps: &[TimelineGapDto],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> TimelineStatsDto {
    aggregate(
        (from, to),
        Scope {
            sessions,
            gaps,
            evidence: &Evidence::default(),
            now: to,
            floor: from,
        },
        0,
    )
    .stats
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::store::timestamp;
    use chrono::{Duration, TimeZone};

    fn at(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 2, hour, 0, 0).unwrap()
    }

    fn session(
        id: i64,
        app: &str,
        category: Category,
        from: DateTime<Utc>,
        hours: i64,
    ) -> TimelineSessionDto {
        let to = from + Duration::hours(hours);
        TimelineSessionDto {
            id,
            app_name: app.into(),
            bundle_id: None,
            context_kind: None,
            context: None,
            started_at: timestamp(from),
            ended_at: timestamp(to),
            duration_ms: (to - from).num_milliseconds(),
            active: false,
            category,
            confidence: 0.9,
            window_title: None,
        }
    }

    fn gap(id: i64, kind: GapKind, from: DateTime<Utc>, hours: i64) -> TimelineGapDto {
        let to = from + Duration::hours(hours);
        TimelineGapDto {
            id,
            started_at: timestamp(from),
            ended_at: timestamp(to),
            duration_ms: (to - from).num_milliseconds(),
            kind,
            pause_reason: None,
            ongoing: false,
        }
    }

    #[test]
    fn six_hours_of_sessions_and_one_idle_hour_add_up() {
        let sessions = [
            session(1, "Cursor", Category::Coding, at(8), 3),
            session(2, "Slack", Category::Communication, at(11), 1),
            session(3, "Cursor", Category::Coding, at(13), 2),
        ];
        let gaps = [
            gap(1, GapKind::Idle, at(12), 1),
            gap(2, GapKind::Sleep, at(0), 8),
        ];
        let stats = day_stats(&sessions, &gaps, at(0), at(0) + Duration::days(1));
        assert_eq!(stats.focused_ms, Duration::hours(6).num_milliseconds());
        assert_eq!(stats.idle_ms, Duration::hours(1).num_milliseconds());
        assert_eq!(stats.away_ms, Duration::hours(8).num_milliseconds());
        let by_category: i64 = stats.categories.iter().map(|entry| entry.duration_ms).sum();
        assert_eq!(by_category, stats.focused_ms);
        assert_eq!(stats.categories[0].category, Category::Coding);
        assert_eq!(stats.top_apps[0].app_name, "Cursor");
        assert_eq!(
            stats.top_apps[0].duration_ms,
            Duration::hours(5).num_milliseconds()
        );
    }

    #[test]
    fn sessions_across_midnight_count_only_inside_the_day() {
        let sessions = [session(1, "Zed", Category::Coding, at(23), 2)];
        let day_end = at(0) + Duration::days(1);
        let stats = day_stats(&sessions, &[], at(0), day_end);
        assert_eq!(stats.focused_ms, Duration::hours(1).num_milliseconds());
    }

    #[test]
    fn top_apps_tell_apps_apart_by_bundle_id_not_by_name() {
        let with_bundle = |id, name: &str, bundle: Option<&str>, from| TimelineSessionDto {
            bundle_id: bundle.map(str::to_string),
            ..session(id, name, Category::Coding, from, 1)
        };
        let sessions = [
            // Two different apps that happen to share a name.
            with_bundle(1, "Notes", Some("com.apple.Notes"), at(8)),
            with_bundle(2, "Notes", Some("com.example.notes"), at(9)),
            // One app renamed by an update keeps its single row.
            with_bundle(3, "Code", Some("com.microsoft.VSCode"), at(10)),
            with_bundle(
                4,
                "Visual Studio Code",
                Some("com.microsoft.VSCode"),
                at(11),
            ),
            // Without an id, the name is all there is.
            with_bundle(5, "Legacy", None, at(12)),
        ];
        let stats = day_stats(&sessions, &[], at(0), at(0) + Duration::days(1));
        let rows: Vec<(&str, Option<&str>, i64)> = stats
            .top_apps
            .iter()
            .map(|app| {
                (
                    app.app_name.as_str(),
                    app.bundle_id.as_deref(),
                    app.duration_ms / 3_600_000,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Code", Some("com.microsoft.VSCode"), 2),
                ("Legacy", None, 1),
                ("Notes", Some("com.apple.Notes"), 1),
                ("Notes", Some("com.example.notes"), 1),
            ]
        );
    }

    #[test]
    fn precision_rewound_sessions_count_each_millisecond_once() {
        let sessions = [
            session(1, "Editor", Category::Coding, at(9), 2),
            session(2, "Browser", Category::Research, at(10), 2),
        ];
        let stats = day_stats(&sessions, &[], at(9), at(12));
        assert_eq!(stats.focused_ms, 10_800_000);
        assert_eq!(
            stats.categories.iter().map(|c| c.duration_ms).sum::<i64>(),
            10_800_000
        );
    }
    #[test]
    fn precision_union_and_separate_sources() {
        let start = at(9);
        let range = (start, start + Duration::minutes(100));
        let minute = |n| start.timestamp_millis() + n * 60_000i64;
        let mut a = session(1, "Editor", Category::Coding, start, 1);
        a.ended_at = timestamp(start + Duration::minutes(10));
        let mut b = session(
            2,
            "Browser",
            Category::Research,
            start + Duration::minutes(10),
            1,
        );
        b.ended_at = timestamp(start + Duration::minutes(30));
        let evidence = Evidence {
            local: vec![
                (minute(0), minute(45)),
                (minute(40), minute(60)),
                (minute(75), minute(60)),
            ],
            content: vec![(minute(0), minute(40))],
            imported: vec![(minute(55), minute(70))],
            agents: vec![(minute(5), minute(23)), (minute(6), minute(10))],
            meetings: vec![(minute(7), minute(9))],
            interaction: vec![(minute(7), minute(8))],
            ..Evidence::default()
        };
        let sessions = [a, b];
        let report = aggregate(
            range,
            Scope {
                sessions: &sessions,
                gaps: &[],
                evidence: &evidence,
                now: range.1,
                floor: start,
            },
            7,
        );
        assert_eq!(report.foreground_ms, 1_800_000);
        assert_eq!(report.stats.focused_ms, 1_800_000);
        assert_eq!(report.agent_ms, Some(1_080_000));
        assert_eq!(report.meeting_ms, 120_000);
        assert_eq!(report.interaction_ms, 60_000);
        assert_eq!(report.coverage.basic, Some(0.6));
        assert_eq!(report.coverage.content, Some(0.4));
        assert_eq!(report.coverage.combined, Some(0.7));
        assert_eq!(report.coverage.imported_only_ms, 600_000);
        assert_eq!(report.coverage.partial_days, 1);
    }

    #[test]
    fn precision_eligibility_counts_failures_and_unknown_but_not_exclusions() {
        let start = at(9);
        let end = at(10);
        let m = start.timestamp_millis();
        let mut evidence = Evidence {
            excluded: vec![(m, m + 3000), (m + 2000, m + 4000)],
            failures: vec![(m + 3000, m + 5301)],
            ..Evidence::default()
        };
        let report = aggregate(
            (start, end),
            Scope {
                sessions: &[],
                gaps: &[],
                evidence: &evidence,
                now: start + Duration::milliseconds(6000),
                floor: start + Duration::milliseconds(500),
            },
            1,
        );
        assert_eq!(report.coverage.eligible_ms, 2000);
        assert_eq!(report.coverage.excluded_ms, 3500);
        assert_eq!(report.coverage.expired_ms, 500);
        assert_eq!(report.coverage.failure_ms, 1301);
        assert_eq!(report.coverage.unknown_ms, 699);
        evidence.excluded.push((m, m + 6000));
        let report = aggregate(
            (start, end),
            Scope {
                sessions: &[],
                gaps: &[],
                evidence: &evidence,
                now: start + Duration::milliseconds(6000),
                floor: start,
            },
            2,
        );
        assert_eq!(report.coverage.basic, None);
        assert_eq!(report.coverage.reason, Some("noEligibleTime"));
    }
    #[test]
    fn precision_dst_local_boundaries_and_expired_history() {
        use chrono_tz::America::New_York;
        for (month, day, hours) in [(3, 8, 23), (11, 1, 25)] {
            let from = New_York
                .with_ymd_and_hms(2026, month, day, 0, 0, 0)
                .unwrap()
                .to_utc();
            let to = New_York
                .with_ymd_and_hms(2026, month, day + 1, 0, 0, 0)
                .unwrap()
                .to_utc();
            let runs = vec![(from.timestamp_millis(), to.timestamp_millis())];
            assert_eq!(days(runs[0].0, runs[0].1, &New_York, &runs, &runs), (1, 0));
            assert_eq!(days(runs[0].0, runs[0].1, &Utc, &runs, &runs), (2, 0));
            let evidence = Evidence {
                local: runs,
                ..Default::default()
            };
            let report = aggregate(
                (from, to),
                Scope {
                    sessions: &[],
                    gaps: &[],
                    evidence: &evidence,
                    now: to,
                    floor: from,
                },
                0,
            );
            assert_eq!(report.coverage.eligible_ms, hours * 3_600_000);
            assert_eq!(report.coverage.basic, Some(1.0));
            let report = aggregate(
                (from, to),
                Scope {
                    sessions: &[],
                    gaps: &[],
                    evidence: &evidence,
                    now: to,
                    floor: to,
                },
                0,
            );
            assert_eq!(report.coverage.expired_ms, hours * 3_600_000);
            assert_eq!(report.coverage.reason, Some("expired"));
        }
    }
}
