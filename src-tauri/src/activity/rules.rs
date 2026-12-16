//! The edit log belongs to the encrypted activity store. Replaying it over the
//! current foreground projection avoids storing copies of revoked evidence.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{query::query, row::Row};
use sqlx_sqlite::SqliteConnection;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

use super::{
    attribution::{opaque, resolve_attribution, Candidate, Evidence, Origin},
    settings::{ActivitySettings, CaptureLevel},
    sources::{Scope, Source, SourceEvent},
    store::{parse_time, timestamp, ActivityStore, StoreError},
    timeline::{
        self,
        blocks::{self, Folder, Intent, Objectives, Piece},
        categorize::Category,
        context::{committed_url, editor_workspace, project_root},
        TimelineView,
    },
    ActivityState,
};
use crate::domain::types::AppError;

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Action {
    Preview,
    Erase,
    Apply,
    Undo,
    Start,
    End,
    Recover,
    AllowFolder,
    ForgetFolder,
}
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    action: Action,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    revision: i64,
    edit: Option<Edit>,
    token: Option<String>,
    label: Option<String>,
    minutes: Option<u32>,
    absent_minutes: Option<u32>,
    sleep_minutes: Option<u32>,
    folder_id: Option<i64>,
    #[serde(skip)]
    chosen: Option<PathBuf>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Correction,
    Rule,
    Split,
    Merge,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
enum Field {
    #[default]
    App,
    Title,
    Url,
    Path,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Edit {
    kind: Kind,
    from_ms: i64,
    to_ms: i64,
    #[serde(default)]
    objective: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    field: Field,
    #[serde(default)]
    pattern: String,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    future: bool,
    split_ms: Option<i64>,
}
#[derive(Debug, Serialize, Deserialize)]
struct Revision {
    edit: Edit,
    records: BTreeSet<i64>,
}
#[derive(Default)]
struct Plan {
    revision: i64,
    edits: Vec<(i64, Revision)>,
    intents: Vec<Intent>,
    folders: Vec<(i64, PathBuf)>,
    stale: bool,
}
fn invalid() -> StoreError {
    StoreError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "Invalid or outdated activity change",
    ))
}
fn time(ms: i64) -> Result<DateTime<Utc>, StoreError> {
    DateTime::from_timestamp_millis(ms).ok_or_else(invalid)
}
fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
}
fn contextual(settings: &ActivitySettings) -> bool {
    settings.capture_level >= CaptureLevel::Contextual
}
fn documents(settings: &ActivitySettings) -> bool {
    contextual(settings) && settings.capture_fields.document
}
fn short_path(value: &str) -> Option<String> {
    value
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| valid(s))
        .map(str::to_owned)
}

impl Edit {
    fn normalized(mut self, settings: &ActivitySettings, now: i64) -> Result<Self, StoreError> {
        if self.from_ms >= self.to_ms
            || self.to_ms > now
            || self.from_ms < timeline::retention_floor(settings, time(now)?).timestamp_millis()
        {
            return Err(invalid());
        }
        if self.kind == Kind::Split {
            if !self
                .split_ms
                .is_some_and(|m| m > self.from_ms && m < self.to_ms)
            {
                return Err(invalid());
            }
            self.objective.clear();
            self.tags.clear();
        } else {
            self.split_ms = None;
            self.objective = self.objective.trim().to_string();
            if !valid(&self.objective) || self.objective.len() > 240 || self.tags.len() > 32 {
                return Err(invalid());
            }
            let mut known = BTreeSet::new();
            self.tags = self
                .tags
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty() && known.insert(t.clone()))
                .collect();
            if self.tags.iter().any(|t| !valid(t) || t.len() > 120) {
                return Err(invalid());
            }
        }
        if self.kind != Kind::Rule {
            self.future = false;
            self.pattern.clear();
        } else {
            self.pattern = self.pattern.trim().to_owned();
            if !valid(&self.pattern) {
                return Err(invalid());
            }
            match self.field {
                Field::Url if contextual(settings) && settings.capture_fields.url => {
                    self.pattern = committed_url(&self.pattern, false).ok_or_else(invalid)?
                }
                Field::Title if contextual(settings) && settings.capture_fields.title => {}
                Field::Path
                    if documents(settings)
                        && Path::new(&self.pattern).is_absolute()
                        && !Path::new(&self.pattern)
                            .components()
                            .any(|c| c == std::path::Component::ParentDir) => {}
                Field::App => {}
                _ => return Err(invalid()),
            }
        }
        Ok(self)
    }
    fn matches(&self, f: &Fact) -> bool {
        if self.kind != Kind::Rule {
            return true;
        }
        match self.field {
            Field::App => f.name.eq_ignore_ascii_case(&self.pattern),
            Field::Title => f
                .context
                .title
                .as_ref()
                .is_some_and(|s| s.to_lowercase().contains(&self.pattern.to_lowercase())),
            Field::Path => f
                .context
                .path
                .as_ref()
                .is_some_and(|s| Path::new(s).starts_with(&self.pattern)),
            Field::Url => f.context.url.as_deref() == Some(self.pattern.as_str()),
        }
    }
}

async fn load(conn: &mut SqliteConnection, from: i64, to: i64) -> Result<Plan, StoreError> {
    let mut p = Plan {
        revision: query("SELECT coalesce(max(id),0) FROM activity_revisions")
            .fetch_one(&mut *conn)
            .await?
            .get(0),
        intents: blocks::intents(conn, from, to).await?,
        ..Plan::default()
    };
    let rows = query(
        "SELECT id,edit FROM activity_revisions r
         WHERE action='edit' AND edit IS NOT NULL AND NOT EXISTS
         (SELECT 1 FROM activity_revisions u WHERE u.action='undo' AND u.target=r.id)
         ORDER BY id",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let edit = serde_json::from_str(row.get(1)).map_err(|_| invalid())?;
        p.edits.push((row.get(0), edit));
    }
    for row in query("SELECT id,path FROM activity_folders ORDER BY id")
        .fetch_all(&mut *conn)
        .await?
    {
        p.folders
            .push((row.get(0), PathBuf::from(row.get::<String, _>(1))));
    }
    p.stale=query("SELECT 1 FROM activity_stale s JOIN day_summaries d ON s.kind='day' AND d.day=s.item AND d.generated_at=s.generated
 WHERE d.day BETWEEN date(?/1000,'unixepoch','localtime') AND date((?-1)/1000,'unixepoch','localtime')
 UNION ALL SELECT 1 FROM activity_stale s JOIN day_hour_reports h ON s.kind='hour' AND h.hour=s.item AND h.generated_at=s.generated
 WHERE h.started_at<? AND h.ended_at>? LIMIT 1").bind(from).bind(to).bind(timestamp(time(to)?)).bind(timestamp(time(from)?)).fetch_optional(conn).await?.is_some();
    Ok(p)
}
#[derive(Clone, Default, PartialEq)]
struct Context {
    title: Option<String>,
    url: Option<String>,
    path: Option<String>,
}
struct Fact {
    id: i64,
    name: String,
    app: String,
    start: i64,
    end: i64,
    context: Context,
    root: Option<PathBuf>,
    local: Option<String>,
    links: Vec<SourceEvent>,
}
struct Input {
    facts: Vec<Fact>,
    scope: Scope,
    documents: BTreeMap<i64, String>,
}
fn candidate(objective: &str, reference: String) -> Candidate {
    Candidate {
        objective: objective.to_string(),
        tags: vec![],
        reference,
        priority: 0,
    }
}
fn root_label(path: &Path) -> String {
    let key = path.to_string_lossy();
    format!(
        "{} · {}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        &opaque("root", &key)[..8]
    )
}

// Drive both rowid lookups from visible sessions. Unary + keeps SQLite from
// scanning the entire retention window via idx_frames_captured_at per session.
// Both timestamps are stored and bound as text.
const SESSION_FRAMES_SQL: &str =
    "SELECT s.id,f.captured_at,f.window_title,f.browser_url,d.document_ref
     FROM json_each(?) j
     CROSS JOIN timeline_sessions s ON s.id = j.value
     CROSS JOIN frames f ON f.id BETWEEN s.first_frame_id AND s.last_frame_id
     LEFT JOIN frame_documents d ON d.frame_id = f.id
     WHERE +f.captured_at >= ? AND +f.captured_at < ?
     ORDER BY s.id, f.captured_at, f.id";

// A session can contain several documents/pages. Keep just the changes in
// their observed order instead of matching every frame to the dominant title.
async fn input(
    store: &ActivityStore,
    settings: &ActivitySettings,
    view: &TimelineView,
    plan: &Plan,
) -> Result<Input, StoreError> {
    use futures_util::TryStreamExt;
    let range = &view.report.coverage;
    let from = time(range.from_ms)?;
    let to = time(range.to_ms)?;
    let mut scope = Scope::new("installation");
    let mut facts = vec![];
    let mut files = BTreeMap::new();
    let sessions: HashMap<_, _> = view.sessions.iter().map(|s| (s.id, s)).collect();
    let folders: Vec<_> = plan.folders.iter().map(|(_, p)| p.clone()).collect();
    let mut changes: HashMap<i64, Vec<(i64, Context)>> = HashMap::new();
    let mut roots = HashMap::new();
    if contextual(settings) && !sessions.is_empty() {
        let mut session_ids: Vec<_> = sessions.keys().copied().collect();
        session_ids.sort_unstable();
        let mut rows = query(SESSION_FRAMES_SQL)
            .bind(serde_json::to_string(&session_ids).map_err(|_| invalid())?)
            .bind(timestamp(view.evidence_floor))
            .bind(timestamp(to))
            .fetch(store.pool());
        while let Some(r) = rows.try_next().await? {
            let id = r.get(0);
            let Some(at) = parse_time(r.get(1)) else {
                continue;
            };
            let c = Context {
                title: r
                    .get::<Option<String>, _>(2)
                    .filter(|_| settings.capture_fields.title),
                url: r
                    .get::<Option<&str>, _>(3)
                    .filter(|_| settings.capture_fields.url)
                    .and_then(|s| committed_url(s, false)),
                path: r
                    .get::<Option<String>, _>(4)
                    .filter(|_| documents(settings)),
            };
            let list = changes.entry(id).or_default();
            if list.last().map_or(true, |(_, prev)| *prev != c) {
                list.push((at.timestamp_millis(), c));
            }
        }
    }
    let agents =
        if settings.coding_agents.any_enabled() && documents(settings) && !folders.is_empty() {
            scope.enable(Source::CodingAgent);
            store
                .enabled_coding_agent_blocks_between(&settings.coding_agents, from, to)
                .await?
        } else {
            Vec::new()
        };
    let mut names: HashMap<i64, BTreeSet<String>> = HashMap::new();
    for &(id, start, end) in &view.report.owned {
        let Some(s) = sessions.get(&id) else { continue };
        let list = changes.get(&id).map(Vec::as_slice).unwrap_or_default();
        let mut a = start;
        let mut context = Context::default();
        for (at, next) in list
            .iter()
            .map(|(at, c)| (*at, Some(c)))
            .chain(std::iter::once((end, None)))
        {
            let b = at.min(end);
            if a < b {
                let root = context.path.as_ref().and_then(|path| {
                    names.entry(id).or_default().insert(path.clone());
                    roots
                        .entry(path.clone())
                        .or_insert_with(|| project_root(Path::new(path), &folders))
                        .clone()
                });
                let title = context.title.as_deref().unwrap_or_default();
                let local = editor_workspace(&s.app_name, s.bundle_id.as_deref(), title)
                    .and_then(|v| short_path(&v))
                    .or_else(|| match s.category {
                        Category::Unknown | Category::IdlePersonal => None,
                        _ => Some(s.category.as_db().into()),
                    });
                let mut links = vec![];
                if let Some(project) = &root {
                    for block in &agents {
                        if block.cwd.as_deref().map(Path::new) == Some(project.as_path())
                            && parse_time(&block.started_at)
                                .is_some_and(|t| t.timestamp_millis() < b)
                            && parse_time(&block.ended_at)
                                .is_some_and(|t| t.timestamp_millis() >= a)
                        {
                            links.extend(scope.coding(
                                &project.to_string_lossy(),
                                block.source,
                                &block.session_id,
                                a,
                            ));
                        }
                    }
                }
                facts.push(Fact {
                    id,
                    name: s.app_name.clone(),
                    app: s.bundle_id.clone().unwrap_or_else(|| s.app_name.clone()),
                    start: a,
                    end: b,
                    context: context.clone(),
                    root,
                    local,
                    links,
                });
            }
            if at >= end {
                break;
            }
            if let Some(c) = next {
                context = c.clone();
            }
            a = at.max(a);
        }
    }
    for (id, paths) in names {
        if paths.len() == 1 {
            if let Some(file) = paths.first().and_then(|s| short_path(s)) {
                files.insert(id, file);
            }
        }
    }
    Ok(Input {
        facts,
        scope,
        documents: files,
    })
}

fn cuts(f: &Fact, p: &Plan, proposal: Option<&Edit>) -> Vec<i64> {
    let mut cuts = vec![f.start, f.end];
    let mut add = |at| {
        if at > f.start && at < f.end {
            cuts.push(at);
        }
    };
    for (_, r) in &p.edits {
        if r.records.contains(&f.id) || r.edit.future {
            add(r.edit.from_ms);
            add(r.edit.to_ms);
            if let Some(at) = r.edit.split_ms {
                add(at);
            }
        }
    }
    if let Some(at) = proposal.and_then(|e| e.split_ms) {
        add(at);
    }
    for i in &p.intents {
        add(i.started_at);
        if let Some(at) = i.ended_at {
            add(at);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}
fn piece(f: &Fact, p: &Plan, scope: &Scope, start: i64, end: i64) -> Piece {
    let mut evidence = Evidence {
        links: &f.links,
        ..Default::default()
    };
    if let Some(local) = &f.local {
        evidence.local = Some(candidate(local, format!("session:{}", f.id)));
    }
    if let Some(root) = &f.root {
        evidence.roots.push(candidate(
            &root_label(root),
            root.to_string_lossy().into_owned(),
        ));
    }
    if let Some(i) = p
        .intents
        .iter()
        .rev()
        .find(|i| i.started_at <= start && i.ended_at.map_or(true, |t| start < t))
    {
        evidence.intent = Some(candidate(&i.label, format!("intent:{}", i.id)));
        if let Some(h) = &mut evidence.intent {
            h.tags.push(i.label.clone());
        }
    }
    let mut rules = vec![];
    let mut split = false;
    for (revision, r) in &p.edits {
        let e = &r.edit;
        if !(e.from_ms..e.to_ms).contains(&start)
            || (!e.future && !r.records.contains(&f.id))
            || !e.matches(f)
        {
            continue;
        }
        let mut c = candidate(&e.objective, format!("revision:{revision}"));
        c.tags = e.tags.clone();
        c.priority = i64::from(e.priority);
        match e.kind {
            Kind::Split => split |= e.split_ms == Some(start),
            Kind::Merge => {
                split = false;
                evidence.correction = Some(c);
            }
            Kind::Correction => evidence.correction = Some(c),
            Kind::Rule => rules.push(c),
        }
    }
    let mut attribution = resolve_attribution(&evidence, &rules, scope);
    if attribution.origin == Origin::Link
        && !attribution.pending
        && f.links.iter().all(|e| e.source == Source::CodingAgent)
    {
        if let Some(root) = &f.root {
            attribution.objective = Some(root_label(root));
        }
    }
    Piece {
        interruption: false,
        session_id: f.id,
        start_ms: start,
        end_ms: end,
        app: f.app.clone(),
        split,
        attribution,
    }
}
fn build(p: &Plan, input: &Input, reminder: bool) -> Objectives {
    let mut result = Objectives {
        version: 1,
        revision: p.revision,
        can_undo: !p.edits.is_empty(),
        stale: p.stale,
        intent: p.intents.last().cloned(),
        unavailable: input.scope.unavailable(),
        roots: p
            .folders
            .iter()
            .map(|(id, path)| Folder {
                id: *id,
                name: root_label(path),
            })
            .collect(),
        ..Default::default()
    };
    if let Some(i) = &mut result.intent {
        i.reminder = reminder;
    }
    for f in &input.facts {
        for w in cuts(f, p, None).windows(2) {
            result.pieces.push(piece(f, p, &input.scope, w[0], w[1]));
        }
    }
    result.group();
    result
}

fn limit_history(plan: &mut Plan, floor: i64) {
    plan.edits
        .retain(|(_, r)| r.edit.future || r.edit.from_ms >= floor);
    plan.intents
        .retain(|i| i.ended_at.map_or(true, |end| end >= floor));
}

pub(crate) async fn project(
    store: &ActivityStore,
    settings: &ActivitySettings,
    view: &mut TimelineView,
    reminder: bool,
    scope: &Scope,
    bindings: &[(i64, SourceEvent)],
) -> Result<(), StoreError> {
    let c = &view.report.coverage;
    let mut tx = store.pool().begin().await?;
    let mut p = load(&mut tx, c.from_ms, c.to_ms).await?;
    tx.commit().await?;
    limit_history(&mut p, view.evidence_floor.timestamp_millis());
    if c.to_ms <= view.evidence_floor.timestamp_millis() {
        p.folders.clear();
        p.intents.clear();
        p.edits.clear();
    }
    let mut data = input(store, settings, view, &p).await?;
    let coding = !data.scope.unavailable().contains(&Source::CodingAgent);
    // Connector evidence is ephemeral. An explicit authorized binding to a
    // retained local session is required. Time proximity is insufficient.
    if contextual(settings) && !bindings.is_empty() {
        data.scope = scope.clone();
        data.scope.disable(Source::CodingAgent);
        let mut by_id: HashMap<i64, Vec<SourceEvent>> = HashMap::new();
        for (id, event) in bindings {
            if event.source != Source::CodingAgent {
                by_id.entry(*id).or_default().push(event.clone());
            }
        }
        for fact in &mut data.facts {
            if let Some(bound) = by_id.get(&fact.id) {
                fact.links.extend(
                    data.scope
                        .reconcile(bound)
                        .into_iter()
                        .filter(|e| (fact.start..fact.end).contains(&e.at)),
                );
            }
        }
        if coding {
            data.scope.enable(Source::CodingAgent);
        }
    }
    let mut projection = build(&p, &data, reminder);
    // Replay the preceding active rule set at exactly the same boundaries.
    // The revision's labels stay local and are not part of the wire DTO.
    if p.edits.pop().is_some() {
        let mut previous = Vec::with_capacity(projection.pieces.len());
        let mut facts = data.facts.iter().peekable();
        for row in &projection.pieces {
            while facts.peek().is_some_and(|f| f.end <= row.start_ms) {
                facts.next();
            }
            if let Some(f) = facts.peek().filter(|f| {
                f.id == row.session_id && f.start <= row.start_ms && row.end_ms <= f.end
            }) {
                previous.push(
                    piece(f, &p, &data.scope, row.start_ms, row.end_ms)
                        .attribution
                        .objective,
                );
            } else {
                break;
            }
        }
        if previous.len() == projection.pieces.len() {
            projection.previous = Some(previous);
        }
    }
    // Carry forward only reconciled links that still refer to visible,
    // retained evidence. Never expose raw event bindings to the renderer.
    view.report.events = data
        .facts
        .iter()
        .flat_map(|f| &f.links)
        .filter(|e| e.source != Source::CodingAgent)
        .cloned()
        .collect();
    view.report.objectives = Some(projection);
    view.report.documents = data.documents;
    Ok(())
}

pub(crate) async fn mark_stale(
    conn: &mut SqliteConnection,
    revision: i64,
    from: i64,
    to: i64,
) -> Result<(), StoreError> {
    if to <= from {
        return Ok(());
    }
    query("INSERT OR REPLACE INTO activity_stale SELECT 'day',day,generated_at,? FROM day_summaries
 WHERE day BETWEEN date(?/1000,'unixepoch','localtime') AND date((?-1)/1000,'unixepoch','localtime')")
 .bind(revision).bind(from).bind(to).execute(&mut *conn).await?;
    query("INSERT OR REPLACE INTO activity_stale SELECT 'hour',hour,generated_at,? FROM day_hour_reports WHERE started_at<? AND ended_at>?")
 .bind(revision).bind(timestamp(time(to)?)).bind(timestamp(time(from)?)).execute(&mut *conn).await?;
    Ok(())
}

async fn preview(
    store: &ActivityStore,
    settings: &ActivitySettings,
    p: &mut Plan,
    edit: Edit,
    now: DateTime<Utc>,
) -> Result<(Value, Revision, Vec<(i64, i64)>), StoreError> {
    let mut records = BTreeSet::new();
    let mut changed = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    let mut impacts = vec![];
    let mut delta = 0;
    let mut states = vec![];
    if !edit.future {
        let view = timeline::base_view(
            store,
            settings,
            time(edit.from_ms)?,
            time(edit.to_ms)?,
            now,
            &[],
        )
        .await?;
        let data = input(store, settings, &view, p).await?;
        for f in data.facts.iter().filter(|f| edit.matches(f)) {
            records.insert(f.id);
        }
        if records.is_empty() {
            return Err(invalid());
        }
        let candidate = Revision {
            edit: edit.clone(),
            records: records.clone(),
        };
        let mut changes = Some((p.revision + 1, candidate));
        for f in data.facts.iter().filter(|f| edit.matches(f)) {
            for w in cuts(f, p, Some(&edit)).windows(2) {
                let original = piece(f, p, &data.scope, w[0], w[1]);
                p.edits.push(changes.take().ok_or_else(invalid)?);
                let result = piece(f, p, &data.scope, w[0], w[1]);
                changes = p.edits.pop();
                let before = &original.attribution;
                let after = &result.attribution;
                let protected = edit.kind == Kind::Rule
                    && (after.pending
                        || after.origin != Origin::Rule
                        || !after.references.contains(&opaque(
                            "evidence",
                            &format!("revision:{}", p.revision + 1),
                        )));
                if protected {
                    conflicts.insert(f.id);
                }
                if before != after || original.split != result.split {
                    changed.insert(f.id);
                    impacts.push((w[0], w[1]));
                    let owned = |a: &super::attribution::Attribution| {
                        i64::from(a.objective.as_deref() == Some(&edit.objective))
                    };
                    delta += (owned(after) - owned(before)) * (w[1] - w[0]);
                }
                states.push((original, result));
            }
        }
        if edit.kind == Kind::Split && changed.is_empty() {
            return Err(invalid());
        }
    }
    let preview = json!({"records":records,"changed":changed,"conflicts":conflicts,"deltaMs":delta,"fromMs":edit.from_ms,"toMs":edit.to_ms});
    let token = opaque(
        "preview",
        &json!([p.revision, edit, settings, states, preview]).to_string(),
    );
    let mut output = preview;
    output["token"] = json!(token);
    Ok((output, Revision { edit, records }, impacts))
}

fn minutes(n: Option<u32>) -> Result<Option<i64>, StoreError> {
    if n == Some(0) {
        return Err(invalid());
    }
    Ok(n.map(|n| i64::from(n) * 60000))
}

pub(crate) async fn execute(
    store: &ActivityStore,
    settings: &ActivitySettings,
    now: DateTime<Utc>,
    request: Request,
    authorized: impl Fn() -> bool,
) -> Result<Value, StoreError> {
    if !authorized() {
        return Err(invalid());
    }
    blocks::settle(store, now).await?;
    let at = now.timestamp_millis();
    // Hold the SQLite writer reservation through re-reading the exact inputs and
    // committing the inverse, edit and affected summary versions together.
    let mut tx = store.pool().begin_with("BEGIN IMMEDIATE").await?;
    let (start, end) = request
        .edit
        .as_ref()
        .map(|e| (e.from_ms, e.to_ms))
        .unwrap_or((at, at));
    let mut p = load(&mut tx, start, end).await?;
    limit_history(&mut p, settings.detail_floor(now).timestamp_millis());
    if p.revision != request.revision {
        return Err(invalid());
    }
    let mut target = None;
    let mut encoded = None;
    let mut from = at;
    let mut to = at;
    let mut impacts = Vec::new();
    let action = match request.action {
        Action::Preview | Action::Apply => {
            let edit = request.edit.ok_or_else(invalid)?.normalized(settings, at)?;
            let (result, mut revision, affected) =
                preview(store, settings, &mut p, edit, now).await?;
            if !authorized() {
                return Err(invalid());
            }
            if request.action == Action::Preview {
                tx.rollback().await?;
                return Ok(result);
            }
            if request.token.as_deref() != result["token"].as_str() {
                return Err(invalid());
            }
            if revision.edit.future {
                revision.edit.from_ms = at;
                revision.edit.to_ms = i64::MAX;
            }
            from = revision.edit.from_ms;
            to = revision.edit.to_ms;
            impacts = affected;
            encoded = Some(serde_json::to_string(&revision).map_err(|_| invalid())?);
            "edit"
        }
        Action::Erase => {
            from = request.from_ms.ok_or_else(invalid)?;
            to = request.to_ms.ok_or_else(invalid)?;
            if from >= to || to > at || from < 0 {
                return Err(invalid());
            }
            impacts.push((from, to));
            "erase"
        }
        Action::Undo => {
            let (id, r) = p.edits.pop().ok_or_else(invalid)?;
            target = Some(id);
            from = r
                .edit
                .from_ms
                .max(timeline::retention_floor(settings, now).timestamp_millis());
            to = r.edit.to_ms.min(at);
            if from < to {
                let view =
                    timeline::base_view(store, settings, time(from)?, time(to)?, now, &[]).await?;
                let data = input(store, settings, &view, &p).await?;
                for fact in &data.facts {
                    if (r.edit.future || r.records.contains(&fact.id)) && r.edit.matches(fact) {
                        impacts.push((fact.start, fact.end));
                    }
                }
            }
            "undo"
        }
        Action::Start => {
            let label = request
                .label
                .as_deref()
                .map(str::trim)
                .filter(|s| valid(s) && s.len() <= 240)
                .ok_or_else(invalid)?;
            if !settings.enabled
                || p.intents
                    .last()
                    .is_some_and(|i| i.ended_at.map_or(true, |end| end > at))
            {
                return Err(invalid());
            }
            let deadline = minutes(request.minutes)?.map(|m| at + m);
            target=Some(query("INSERT INTO activity_intents(label,start_ms,deadline,absent_ms,sleep_ms,resume_ms) VALUES(?,?,?,?,?,?)")
          .bind(label).bind(at).bind(deadline).bind(minutes(request.absent_minutes)?).bind(minutes(request.sleep_minutes)?).bind(at).execute(&mut *tx).await?.last_insert_rowid());
            "start"
        }
        Action::End => {
            let i = p
                .intents
                .last()
                .filter(|i| i.ended_at.is_none() && i.started_at <= at)
                .ok_or_else(invalid)?;
            target = Some(i.id);
            query("UPDATE activity_intents SET end_ms=?,reason='manual' WHERE id=?")
                .bind(at)
                .bind(i.id)
                .execute(&mut *tx)
                .await?;
            "end"
        }
        Action::Recover => {
            let i = p
                .intents
                .last()
                .filter(|i| matches!(i.reason.as_deref(), Some("absence" | "sleep" | "scheduled")))
                .ok_or_else(invalid)?;
            target = Some(i.id);
            from = i.ended_at.ok_or_else(invalid)?;
            if from > at || !settings.enabled {
                return Err(invalid());
            }
            impacts.push((from, at));
            query("UPDATE activity_intents SET end_ms=NULL,reason=NULL,resume_ms=?,deadline=CASE WHEN deadline>? THEN deadline END WHERE id=?")
            .bind(at).bind(at).bind(i.id).execute(&mut *tx).await?;
            "recover"
        }
        Action::AllowFolder => {
            if !documents(settings) {
                return Err(invalid());
            }
            let path = request.chosen.ok_or_else(invalid)?.canonicalize()?;
            if !path.is_dir() || path.parent().is_none() {
                return Err(invalid());
            }
            query("INSERT INTO activity_folders(path) VALUES(?)")
                .bind(path.to_str().ok_or_else(invalid)?)
                .execute(&mut *tx)
                .await?;
            "folder"
        }
        Action::ForgetFolder => {
            if query("DELETE FROM activity_folders WHERE id=?")
                .bind(request.folder_id.ok_or_else(invalid)?)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                != 1
            {
                return Err(invalid());
            }
            "forget"
        }
    };
    let revision =
        query("INSERT INTO activity_revisions(action,from_ms,to_ms,target,edit) VALUES(?,?,?,?,?)")
            .bind(action)
            .bind(from)
            .bind(to)
            .bind(target)
            .bind(encoded)
            .execute(&mut *tx)
            .await?
            .last_insert_rowid();
    if action == "erase" {
        super::store::erase_interval(&mut tx, settings, revision, time(from)?, time(to)?).await?;
    }
    for (a, b) in timeline::stats::union(impacts) {
        query("DELETE FROM project_facts WHERE start_ms<? AND end_ms>?")
            .bind(b)
            .bind(a)
            .execute(&mut *tx)
            .await?;
        mark_stale(&mut tx, revision, a, b).await?;
    }
    if !authorized() {
        return Err(invalid());
    }
    tx.commit().await?;
    Ok(json!({"revision":revision}))
}

#[tauri::command]
pub async fn activity_edit(
    app: AppHandle,
    state: State<'_, ActivityState>,
    mut request: Request,
) -> Result<Value, AppError> {
    let error = || {
        AppError::new(
            "activity_edit_failed",
            "Refresh activity and review the interval and permissions.",
        )
    };
    let runtime = state.runtime().ok_or_else(error)?;
    let settings = runtime.shared.settings();
    let profile = crate::commands::active_profile(&app);
    let timeline::StoreAccess::Open(store) = timeline::store_access(runtime).await else {
        return Err(error());
    };
    if request.action == Action::AllowFolder {
        if !documents(&settings) {
            return Err(error());
        }
        let handle = app.clone();
        let chosen = tauri::async_runtime::spawn_blocking(move || {
            handle.dialog().file().blocking_pick_folder()
        })
        .await
        .map_err(|_| error())?;
        let Some(path) = chosen else {
            return Ok(Value::Null);
        };
        request.chosen = Some(path.into_path().map_err(|_| error())?);
    }
    let write = request.action != Action::Preview;
    let result = execute(&store, &settings, Utc::now(), request, || {
        runtime.shared.settings() == settings && crate::commands::active_profile(&app) == profile
    })
    .await
    .map_err(|_| error())?;
    if write {
        let _ = app.emit(
            timeline::TIMELINE_EVENT,
            json!({"changed":true,"privacy":true}),
        );
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{key::MemoryKeyStore, store::ACTIVITY_DB_FILE};
    use chrono::{Duration, TimeZone};

    async fn fixture() -> (tempfile::TempDir, ActivityStore, DateTime<Utc>) {
        let dir = tempfile::tempdir().unwrap();
        let store = ActivityStore::open(
            &dir.path().join(ACTIVITY_DB_FILE),
            &MemoryKeyStore::default(),
        )
        .await
        .unwrap();
        let midnight = Utc.with_ymd_and_hms(2026, 10, 2, 0, 0, 0).unwrap();
        for (offset, title) in [
            (-2, "expired"),
            (-1, "retained"),
            (1, "new"),
            (2, "end"),
            (0, "hidden"),
        ] {
            query("INSERT INTO frames(captured_at,app_name,window_title,text_source) VALUES(?,'Editor',?,'none')")
                .bind(timestamp(midnight + Duration::seconds(offset)))
                .bind(title)
                .execute(store.pool())
                .await
                .unwrap();
        }
        for (first, last) in [(1, 4), (5, 5)] {
            query("INSERT INTO timeline_sessions(app_name,started_at,ended_at,duration_ms,first_frame_id,last_frame_id,frame_count,status,category)
                   VALUES('Editor',?,?,4000,?,?,?,'closed','coding')")
                .bind(timestamp(midnight - Duration::seconds(2)))
                .bind(timestamp(midnight + Duration::seconds(2)))
                .bind(first)
                .bind(last)
                .bind(last - first + 1)
                .execute(store.pool())
                .await
                .unwrap();
        }
        (dir, store, midnight)
    }

    #[tokio::test]
    async fn session_frames_use_primary_keys_with_and_without_statistics() {
        let (_dir, store, midnight) = fixture().await;
        let mut conn = store.pool().acquire().await.unwrap();
        // Model retained history: on a two-session toy database ANALYZE can
        // make a full scan cheaper than a lookup, regardless of the query.
        query("WITH RECURSIVE history(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<1024)
               INSERT INTO frames(captured_at,app_name,text_source) SELECT ?, 'Editor', 'none' FROM history")
            .bind(timestamp(midnight - Duration::days(1)))
            .execute(&mut *conn)
            .await
            .unwrap();
        query("INSERT INTO timeline_sessions(app_name,started_at,ended_at,duration_ms,first_frame_id,last_frame_id,frame_count,status,category)
               SELECT app_name,captured_at,captured_at,0,id-7,id,8,'closed','coding'
               FROM frames WHERE id > 5 AND (id - 5) % 8 = 0")
            .execute(&mut *conn)
            .await
            .unwrap();
        let sql = format!("EXPLAIN QUERY PLAN {SESSION_FRAMES_SQL}");
        for analyzed in [false, true] {
            if analyzed {
                query("ANALYZE").execute(&mut *conn).await.unwrap();
            }
            let rows = query(&sql)
                .bind("[1]")
                .bind(timestamp(midnight - Duration::seconds(1)))
                .bind(timestamp(midnight + Duration::seconds(2)))
                .fetch_all(&mut *conn)
                .await
                .unwrap();
            let plan = rows
                .iter()
                .map(|r| r.get::<&str, _>("detail"))
                .collect::<Vec<_>>()
                .join("\n");
            eprintln!("ANALYZE={analyzed}\n{plan}");
            for alias in ["s", "f", "d"] {
                assert!(
                    plan.contains(&format!("SEARCH {alias} USING INTEGER PRIMARY KEY")),
                    "{plan}"
                );
            }
            assert!(
                !plan.contains("SCAN s") && !plan.contains("idx_frames_captured_at"),
                "{plan}"
            );
        }
    }

    #[tokio::test]
    async fn session_frames_keep_only_visible_retained_context_across_midnight() {
        let (_dir, store, from) = fixture().await;
        let to = from + Duration::seconds(2);
        let floor = from - Duration::seconds(1);
        let mut view = TimelineView {
            evidence_floor: floor,
            sessions: timeline::db::sessions_between(&store, from, to)
                .await
                .unwrap(),
            ..Default::default()
        };
        view.sessions.retain(|s| s.id == 1);
        view.report.coverage.from_ms = from.timestamp_millis();
        view.report.coverage.to_ms = to.timestamp_millis();
        view.report.owned = vec![(1, from.timestamp_millis(), to.timestamp_millis())];
        let data = input(
            &store,
            &ActivitySettings::default(),
            &view,
            &Plan::default(),
        )
        .await
        .unwrap();
        assert_eq!(data.facts.len(), 2);
        assert_eq!(data.facts[0].context.title.as_deref(), Some("retained"));
        assert_eq!(data.facts[1].context.title.as_deref(), Some("new"));

        let rows = query(SESSION_FRAMES_SQL)
            .bind("[1]")
            .bind(timestamp(floor))
            .bind(timestamp(to))
            .fetch_all(store.pool())
            .await
            .unwrap();
        let titles: Vec<&str> = rows.iter().map(|r| r.get(2)).collect();
        assert_eq!(titles, ["retained", "new"]);
    }
}
