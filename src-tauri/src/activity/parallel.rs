//! Optional read-only observations. No recorder handle, stream, audio content,
//! process ID, window title or URL crosses the persistence boundary.
use super::filter::{eligible, is_browser};
use super::platform::{ActivityPlatform, PermissionSnapshot, WindowDescriptor};
use super::settings::ActivitySettings;
use super::store::StoreError;
use sqlx::query::query;
use sqlx_sqlite::SqliteConnection;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub struct AudioActivity {
    pub output: Option<Vec<i32>>,
    pub microphone: Option<Vec<i32>>,
}

type Identity = (String, String);
type Observations = BTreeMap<Identity, &'static str>;

fn allowed(w: &WindowDescriptor, s: &ActivitySettings, own: i32) -> bool {
    // A process cannot tell us which tab owns an audio session, or
    // rule out a private background tab. Never join a PID to a browser.
    !is_browser(&w.app_name, w.bundle_id.as_deref())
        && w.browser_url.is_none()
        && !super::engine::is_lock_window(w)
        && eligible(w, s, own, false)
}
fn identity(w: &WindowDescriptor) -> Identity {
    (w.app_name.clone(), w.bundle_id.clone().unwrap_or_default())
}

#[derive(Default, Clone)]
pub(super) struct Sampler {
    last_visibility: Option<i64>,
    current: BTreeMap<(&'static str, Identity), (&'static str, i64, i64)>,
    pending: Vec<(&'static str, Identity)>,
}

impl Sampler {
    pub(super) fn sample(
        &mut self,
        platform: &mut impl ActivityPlatform,
        settings: &ActivitySettings,
        own: i32,
        now: i64,
        permissions: PermissionSnapshot,
    ) {
        if settings.window_visibility
            && self
                .last_visibility
                .map_or(true, |last| now - last >= 10_000)
        {
            self.last_visibility = Some(now);
            let mut rows = Observations::new();
            if let Some(windows) = permissions
                .screen_recording
                .is_granted()
                .then(|| platform.parallel_windows())
                .flatten()
            {
                let rejected: HashSet<_> = windows
                    .iter()
                    .filter(|(w, _)| !allowed(w, settings, own))
                    .map(|(w, _)| w.pid)
                    .collect();
                for (w, visible) in &windows {
                    if rejected.contains(&w.pid) {
                        continue;
                    }
                    let state = rows.entry(identity(w)).or_insert("hidden");
                    if *visible {
                        *state = "visible";
                    }
                }
            } else {
                rows.insert(Identity::default(), "unavailable");
            }
            self.observe("visibility", rows, now, 12_500);
        }
        if !settings.audio_activity {
            return;
        }
        let audio = platform.audio_activity();
        let pids: Vec<_> = audio
            .output
            .iter()
            .chain(audio.microphone.iter())
            .flatten()
            .copied()
            .collect();
        let windows = if pids.is_empty() {
            vec![]
        } else {
            platform.audio_windows(&pids)
        };
        for (signal, list) in [("output", audio.output), ("microphone", audio.microphone)] {
            let mut rows = Observations::new();
            match list {
                None => {
                    rows.insert(Identity::default(), "unavailable");
                }
                Some(pids) if pids.is_empty() => {
                    rows.insert(Identity::default(), "inactive");
                }
                Some(pids) => {
                    for pid in pids {
                        let mut found = windows.iter().filter(|w| w.pid == pid);
                        let Some(window) = found.next() else {
                            rows.insert(Identity::default(), "unavailable");
                            continue;
                        };
                        if allowed(window, settings, own)
                            && found.all(|w| {
                                allowed(w, settings, own) && identity(w) == identity(window)
                            })
                        {
                            rows.insert(identity(window), "active");
                        }
                    }
                }
            }
            self.observe(signal, rows, now, 4_000);
        }
    }

    // Duration requires successive confirmations in the same consent epoch.
    fn observe(&mut self, signal: &'static str, rows: Observations, now: i64, max_gap: i64) {
        self.current
            .retain(|(kind, id), _| *kind != signal || rows.contains_key(id));
        for (id, state) in rows {
            let key = (signal, id);
            let start = self
                .current
                .get(&key)
                .filter(|(previous, _, last)| {
                    *previous == state && (0..=max_gap).contains(&(now - last))
                })
                .map_or(now, |v| v.1);
            self.current.insert(key.clone(), (state, start, now));
            self.pending.push(key);
        }
    }
    pub(super) async fn persist(&mut self, conn: &mut SqliteConnection) -> Result<(), StoreError> {
        for key in self.pending.drain(..) {
            let (signal, (app, bundle)) = &key;
            let (state, start, end) = self.current[&key];
            query(
                "INSERT INTO parallel_intervals(start_ms,end_ms,app_name,bundle_id,signal,state)
                VALUES (?,?,?,?,?,?) ON CONFLICT(start_ms,signal,app_name,bundle_id)
                DO UPDATE SET end_ms=MAX(end_ms,excluded.end_ms),state=excluded.state",
            )
            .bind(start)
            .bind(end)
            .bind(app)
            .bind(bundle)
            .bind(*signal)
            .bind(state)
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }
}
