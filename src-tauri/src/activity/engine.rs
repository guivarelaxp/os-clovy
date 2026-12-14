//! The capture engine: one `tick` every 2 s on a dedicated thread. Each tick
//! reads permissions, evaluates the capture state, records pause transitions,
//! and, while active, captures the focused window (accessibility text first,
//! OCR fallback), secondary displays, input events, and clipboard changes,
//! dropping everything that an exclusion rule matches before it is read.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDateTime, Utc};

use super::filter::{clean_link, eligible, is_protected_video, within_work_hours};
use super::health::{self, Observation, Progress, Retry};
use super::input::{clipboard_event, normalize_input, FocusTracker};
use super::input::{Boundaries, Boundary};
use super::key::ActivityKeyStore;
use super::platform::Change;
use super::platform::{ActivityPermission, ActivityPlatform, PermissionSnapshot, WindowDescriptor};
use super::schedule::{
    evaluate_for, low_disk_next, plan_tick, resolve_level, CaptureDecision, CaptureState,
    GateInputs, StoreStatus,
};
use super::settings::ActivitySettings;
use super::settings::CaptureLevel;
use super::store::{
    timestamp, ActivityStore, NewFrame, NewSecondaryFrame, PauseReason, StoreError, TextSource,
};

/// Accessibility text shorter than this (non-whitespace chars) is treated as
/// "no text": usually only window chrome, so OCR reads the content instead.
pub const MIN_ACCESSIBILITY_CHARS: usize = 20;

pub trait Clock: Send {
    fn now_utc(&self) -> DateTime<Utc>;
    fn now_local(&self) -> NaiveDateTime;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn now_local(&self) -> NaiveDateTime {
        Local::now().naive_local()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct StoreSlot {
    store: Option<ActivityStore>,
    status: StoreStatus,
}

#[derive(Clone, Copy)]
enum Pause {
    Running,
    Manual,
    Until(DateTime<Utc>),
}

#[derive(Default)]
enum SavedFrame {
    #[default]
    Pending,
    Known(Option<String>, chrono::NaiveDate),
    Unavailable,
}

/// State shared by the capture thread, Tauri commands, and the tray.
pub struct ActivityShared {
    settings: Mutex<ActivitySettings>,
    /// Held across a read-modify-write of the settings file
    /// (`update_settings`) so two writers never undo each other.
    settings_update: Mutex<()>,
    pause: Mutex<Pause>,
    generation: AtomicU64,
    revision: AtomicU64,
    progress: Mutex<Progress>,
    boundaries: Mutex<Boundaries>,
    retry_requested: AtomicBool,
    force_tick: AtomicBool,
    state: Mutex<CaptureState>,
    permissions: Mutex<PermissionSnapshot>,
    saved: Mutex<SavedFrame>,
    permission_requests: Mutex<Vec<ActivityPermission>>,
    slot: Mutex<StoreSlot>,
    wake: (Mutex<bool>, Condvar),
}

impl ActivityShared {
    pub fn new(settings: ActivitySettings) -> Self {
        Self {
            progress: Mutex::new(Progress::new(settings.enabled)),
            settings: Mutex::new(settings),
            settings_update: Mutex::new(()),
            pause: Mutex::new(Pause::Running),
            generation: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            boundaries: Mutex::default(),
            retry_requested: AtomicBool::new(false),
            force_tick: AtomicBool::new(false),
            state: Mutex::new(CaptureState::Off),
            permissions: Mutex::new(PermissionSnapshot::UNSUPPORTED),
            saved: Mutex::default(),
            permission_requests: Mutex::new(Vec::new()),
            slot: Mutex::new(StoreSlot {
                store: None,
                status: StoreStatus::Ready,
            }),
            wake: (Mutex::new(false), Condvar::new()),
        }
    }

    pub fn settings(&self) -> ActivitySettings {
        lock(&self.settings).clone()
    }

    /// Changes the settings from their latest value, persists them to
    /// `path`, then publishes them; concurrent updates run one at a time.
    pub fn update_settings(
        &self,
        path: &std::path::Path,
        change: impl FnOnce(&mut ActivitySettings),
    ) -> std::io::Result<ActivitySettings> {
        let _serialized = lock(&self.settings_update);
        let mut settings = self.settings();
        change(&mut settings);
        super::settings::save(path, &settings)?;
        self.set_settings(settings.clone());
        Ok(settings)
    }

    pub(crate) fn update_settings_checked(
        &self,
        path: &std::path::Path,
        authorize: impl FnOnce() -> Result<(), crate::domain::types::AppError>,
        change: impl FnOnce(&mut ActivitySettings),
    ) -> Result<ActivitySettings, crate::domain::types::AppError> {
        let _serialized = lock(&self.settings_update);
        authorize()?;
        let mut settings = self.settings();
        change(&mut settings);
        super::settings::save(path, &settings).map_err(|error| {
            crate::domain::types::AppError::new("activity_settings_save_failed", error.to_string())
        })?;
        self.set_settings(settings.clone());
        Ok(settings)
    }

    pub fn set_settings(&self, settings: ActivitySettings) {
        let mut current = lock(&self.settings);
        self.invalidate();
        if current.ignored_apps != settings.ignored_apps
            || current.ignored_domains != settings.ignored_domains
            || current.retention_days != settings.retention_days
            || current.structured_retention != settings.structured_retention
            || current.retention_floors != settings.retention_floors
        {
            *lock(&self.saved) = SavedFrame::Pending;
        }
        *current = settings;
        drop(current);
        if matches!(self.state(), CaptureState::Error { .. }) {
            self.retry_requested.store(true, Ordering::SeqCst);
        }

        self.wake();
    }

    pub fn retry_capture(&self) {
        *lock(&self.saved) = SavedFrame::Pending;
        self.retry_requested.store(true, Ordering::SeqCst);
        self.wake();
    }

    fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    pub fn manual_pause(&self) -> bool {
        !matches!(*lock(&self.pause), Pause::Running)
    }
    pub fn pause_until(&self) -> Option<String> {
        match *lock(&self.pause) {
            Pause::Until(end) => Some(timestamp(end)),
            _ => None,
        }
    }
    pub fn pause_for_quarter_hour(&self, now: DateTime<Utc>) {
        let mut pause = lock(&self.pause);
        if matches!(*pause, Pause::Running) {
            *pause = Pause::Until(now + chrono::Duration::minutes(15));
            self.invalidate();
            self.wake();
        }
    }
    fn expire_pause(&self, now: DateTime<Utc>) {
        let mut pause = lock(&self.pause);
        if matches!(*pause,Pause::Until(end) if now>=end) {
            *pause = Pause::Running;
            self.invalidate();
        }
    }

    pub fn set_manual_pause(&self, paused: bool) {
        *lock(&self.pause) = if paused {
            Pause::Manual
        } else {
            Pause::Running
        };
        self.invalidate();
        self.wake();
    }
    pub fn health(&self) -> health::Snapshot {
        let mut snapshot = lock(&self.progress).snapshot.clone();
        match &*lock(&self.saved) {
            SavedFrame::Known(at, _) => snapshot.last_stored_at.clone_from(at),
            SavedFrame::Pending | SavedFrame::Unavailable => {
                snapshot.stored_unavailable = true;
                snapshot.coverage = None;
            }
        }
        snapshot
    }
    pub(super) fn observe_progress(&self, now: Instant, awake: bool) -> bool {
        let settings = self.settings();
        let allowed = awake
            && settings.enabled
            && !self.manual_pause()
            && lock(&self.boundaries).blocked == 0
            && within_work_hours(&settings.work_hours, Local::now().naive_local());
        let mut progress = lock(&self.progress);
        if !progress.check(now, allowed) {
            return false;
        }
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.set_state(CaptureState::Error {
            message: "stalled".into(),
        });
        true
    }

    fn enqueue(&self, change: Change, stamp: Instant, at: DateTime<Utc>) {
        let generation = self.generation.load(Ordering::SeqCst);
        let mut queue = lock(&self.boundaries);
        self.revision.fetch_add(1, Ordering::SeqCst);
        queue.push(stamp, at, change, generation);
        drop(queue);
        self.notify();
    }

    pub(super) fn native_change(&self, change: Change, age: Duration) {
        let now = Instant::now();
        let stamp = now.checked_sub(age).unwrap_or(now);
        let at = Utc::now() - chrono::Duration::from_std(age).unwrap_or_default();
        self.enqueue(change, stamp, at);
    }
    pub fn state(&self) -> CaptureState {
        lock(&self.state).clone()
    }

    pub fn permissions(&self) -> PermissionSnapshot {
        *lock(&self.permissions)
    }

    pub fn last_frame_at(&self) -> Option<String> {
        match &*lock(&self.saved) {
            SavedFrame::Known(at, _) => at.clone(),
            _ => None,
        }
    }

    // The timeline can attach a store before the engine opens it, or the
    // status command can arrive first. Neither path implies capture consent.
    pub(super) async fn restore_saved(
        &self,
        path: &std::path::Path,
        keys: &dyn ActivityKeyStore,
        now: DateTime<Utc>,
    ) {
        let generation = self.generation.load(Ordering::SeqCst);
        let date = now.with_timezone(&Local).date_naive();
        let settings = {
            let settings = lock(&self.settings);
            let mut saved = lock(&self.saved);
            match &*saved {
                SavedFrame::Known(_, day) if *day != date => *saved = SavedFrame::Pending,
                SavedFrame::Known(Some(at), _)
                    if super::store::parse_time(at)
                        .map_or(true, |t| t < settings.detail_floor(now)) =>
                {
                    *saved = SavedFrame::Known(None, date);
                    return;
                }
                SavedFrame::Pending => {}
                _ => return,
            }
            settings.clone()
        };
        let store = self.store();
        let mut coverage = None;
        let result = if let Some(db) = &store {
            db.latest_visible_frame(&settings, now).await
        } else {
            match ActivityStore::read_existing(path, keys).await {
                Ok(Some(db)) => {
                    let latest = db.latest_visible_frame(&settings, now).await;
                    coverage = health::today(&db, now).await.ok();
                    db.close().await;
                    latest
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            }
        };
        let mut progress = lock(&self.progress);
        let mut saved = lock(&self.saved);
        if generation == self.generation.load(Ordering::SeqCst)
            && matches!(*saved, SavedFrame::Pending)
        {
            *saved = match result {
                Ok(at) => SavedFrame::Known(at, date),
                Err(_) => SavedFrame::Unavailable,
            };
            if store.is_none() {
                progress.snapshot.coverage = coverage;
            }
        }
    }

    pub fn request_permission(&self, permission: ActivityPermission) {
        lock(&self.permission_requests).push(permission);
        self.wake();
    }

    pub fn store(&self) -> Option<ActivityStore> {
        lock(&self.slot).store.clone()
    }

    /// Replaces the store after a user-confirmed recreate (or clears it).
    pub fn replace_store(&self, store: Option<ActivityStore>, status: StoreStatus) {
        let mut slot = lock(&self.slot);
        self.invalidate();
        *lock(&self.saved) = SavedFrame::Pending;
        self.retry_requested
            .store(status == StoreStatus::Ready, Ordering::SeqCst);
        slot.store = store;
        slot.status = status;
        drop(slot);
        self.wake();
    }

    pub fn take_store(&self) -> Option<ActivityStore> {
        let mut slot = lock(&self.slot);
        self.invalidate();
        *lock(&self.saved) = SavedFrame::Pending;
        slot.store.take()
    }

    /// Makes the capture thread run its next tick now.
    pub fn wake(&self) {
        self.force_tick.store(true, Ordering::SeqCst);
        self.notify();
    }
    fn notify(&self) {
        let (flag, condvar) = &self.wake;
        *lock(flag) = true;
        condvar.notify_all();
    }

    /// Sleeps until `deadline` or an explicit wake.
    pub fn wait_until(&self, deadline: Instant) {
        let (flag, condvar) = &self.wake;
        let mut woken = lock(flag);
        while !*woken {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = condvar
                .wait_timeout(woken, deadline - now)
                .unwrap_or_else(PoisonError::into_inner);
            woken = guard;
        }
        *woken = false;
    }

    fn set_state(&self, state: CaptureState) -> bool {
        let mut current = lock(&self.state);
        let changed = *current != state;
        *current = state;
        changed
    }

    fn set_permissions(&self, permissions: PermissionSnapshot) -> bool {
        let mut current = lock(&self.permissions);
        let changed = *current != permissions;
        *current = permissions;
        changed
    }

    fn set_last_frame_at(&self, at: DateTime<Utc>, revision: u64) {
        let mut saved = lock(&self.saved);
        if self.revision.load(Ordering::SeqCst) == revision {
            *saved = SavedFrame::Known(Some(timestamp(at)), at.with_timezone(&Local).date_naive());
        } else {
            *saved = SavedFrame::Pending;
        }
    }

    fn take_permission_requests(&self) -> Vec<ActivityPermission> {
        std::mem::take(&mut *lock(&self.permission_requests))
    }
}

/// What a tick changed that observers (frontend, tray) care about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickReport {
    pub state_changed: bool,
    pub permissions_changed: bool,
    pub frames: usize,
}

pub struct CaptureEngine<P: ActivityPlatform> {
    platform: P,
    shared: Arc<ActivityShared>,
    keys: Arc<dyn ActivityKeyStore>,
    db_path: PathBuf,
    clock: Box<dyn Clock>,
    own_pid: i32,
    tick: u64,
    focus: FocusTracker,
    open_pause: Option<(i64, PauseReason)>,
    low_disk: bool,
    input_capture_on: bool,
    /// The window whose interval the buffered input belongs to.
    epoch: Option<WindowEpoch>,
    retry: Retry,
    last_at: Option<DateTime<Utc>>,
    last_boundary: Option<(Instant, u64)>,
    last_generation: u64,
    interrupted: Option<&'static str>,
    reduced: bool,
    last_event_frame: Option<DateTime<Utc>>,
    parallel: super::parallel::Sampler,
}

impl<P: ActivityPlatform> CaptureEngine<P> {
    pub fn new(
        platform: P,
        shared: Arc<ActivityShared>,
        keys: Arc<dyn ActivityKeyStore>,
        db_path: PathBuf,
        clock: Box<dyn Clock>,
        own_pid: i32,
    ) -> Self {
        Self {
            platform,
            shared,
            keys,
            db_path,
            clock,
            own_pid,
            tick: 0,
            focus: FocusTracker::default(),
            open_pause: None,
            low_disk: false,
            input_capture_on: false,
            epoch: None,
            retry: Retry::default(),
            last_at: None,
            last_boundary: None,
            last_generation: 0,
            interrupted: Some("unknown"),
            reduced: false,
            last_event_frame: None,
            parallel: Default::default(),
        }
    }

    pub async fn tick(&mut self) -> TickReport {
        self.cycle(self.clock.now_utc(), None).await
    }

    async fn process_boundaries(&mut self) -> bool {
        let (events, lost) = lock(&self.shared.boundaries).drain();
        if lost {
            self.lose_boundary();
        }
        let mut changed = lost;
        for event in events {
            // Once a chunk is lost we cannot attribute queued foreground
            // changes. Lock state is independently latched on ingress.
            if lost && matches!(event.change, Change::Focus(..)) {
                continue;
            }
            let order = (event.stamp, event.sequence);
            if self.last_boundary.is_some_and(|last| order <= last)
                || self.last_at.is_some_and(|last| event.at < last)
                || event.generation != self.shared.generation.load(Ordering::SeqCst)
                || matches!(event.change, Change::Unknown)
            {
                self.lose_boundary();
                changed = true;
                continue;
            }
            self.last_boundary = Some(order);
            let report = self.cycle(event.at, Some(event)).await;
            changed |= report.state_changed || report.permissions_changed || report.frames > 0;
        }
        changed
    }

    fn lose_boundary(&mut self) {
        self.reduced = true;
        self.interrupted = Some("unknown");
        self.reset_buffers();
        lock(&self.shared.progress).snapshot.reduced_quality = true;
    }

    fn reset_buffers(&mut self) {
        self.focus.reset();
        self.parallel = Default::default();
        self.epoch = None;
        self.platform.drain_input_events();
        self.platform.discard_clipboard();
        if self.input_capture_on {
            self.platform.set_input_capture(false);
            self.input_capture_on = false;
        }
    }

    async fn cycle(&mut self, at: DateTime<Utc>, boundary: Option<Boundary>) -> TickReport {
        if boundary.is_none() {
            self.shared.expire_pause(at);
        }
        let revision = self.shared.revision.load(Ordering::SeqCst);
        let generation = self.shared.generation.load(Ordering::SeqCst);
        let settings = self.shared.settings();
        let poll = boundary.is_none();
        if poll {
            for permission in self.shared.take_permission_requests() {
                self.platform.request_permission(permission);
            }
        }
        let permissions = self.platform.permissions();
        let mut permissions_changed = self.shared.set_permissions(permissions);
        if permissions_changed || self.last_generation != generation {
            self.reset_buffers();
            self.last_generation = generation;
        }

        let plan = plan_tick(self.tick, &settings);
        if poll {
            self.tick = self.tick.wrapping_add(1);
        }
        let now = self.clock.now_utc();
        if self.shared.retry_requested.swap(false, Ordering::SeqCst) {
            self.retry = Retry::default();
        }
        if self.retry.failed && self.retry.due.map_or(true, |due| now < due) {
            self.reset_buffers();
            let mut progress = lock(&self.shared.progress);
            if poll {
                progress.snapshot.last_tick_at = Some(timestamp(now));
                progress.last_completed = Instant::now();
            }
            let state = if !settings.enabled {
                CaptureState::Off
            } else if self.shared.manual_pause() {
                CaptureState::Paused {
                    reason: PauseReason::Manual,
                }
            } else if lock(&self.shared.slot).status == StoreStatus::Failed("key".into()) {
                CaptureState::Error {
                    message: "key".into(),
                }
            } else if lock(&self.shared.slot).status == StoreStatus::KeyMissing {
                CaptureState::KeyMissing
            } else {
                CaptureState::Error {
                    message: "storage".into(),
                }
            };
            progress.snapshot.reason = Observation::blocked(&state).reason;
            return TickReport {
                state_changed: self.shared.set_state(state),
                permissions_changed,
                frames: 0,
            };
        }

        if settings.needs_store() {
            if let Err(error) = self.ensure_store(now).await {
                return self.failed(error, now, poll, permissions_changed);
            }
        }
        self.shared
            .restore_saved(&self.db_path, self.keys.as_ref(), now)
            .await;
        let store = self.shared.store();
        if settings.enabled && (plan.disk_check || self.low_disk || boundary.is_some()) {
            let directory = self.db_path.parent().unwrap_or(&self.db_path);
            self.low_disk = low_disk_next(self.low_disk, self.platform.free_disk_bytes(directory));
        }
        let mut state = self.gate(&settings, permissions);
        if matches!(
            boundary.map(|b| b.change),
            Some(Change::Lock(true) | Change::Sleep(true) | Change::Session(true))
        ) && state == CaptureState::Active
        {
            state = CaptureState::Locked;
        }
        let mut obs = Observation::blocked(&state);
        if state == CaptureState::Locked
            && (matches!(boundary.map(|b| b.change), Some(Change::Sleep(true)))
                || lock(&self.shared.boundaries).blocked & 1 != 0)
        {
            obs.reason = "sleep";
        }
        let mut frames = 0;
        let mut committed = false;
        let mut processed = None;
        let mut coverage = None;
        if self.last_at.is_some_and(|last| at < last) {
            self.lose_boundary();
        }
        if lock(&self.shared.progress).stalled {
            self.interrupted = Some("stalled");
        }
        if self.interrupted.is_some() {
            self.reset_buffers();
        }
        if let Some(db) = &store {
            if state == CaptureState::Active && self.last_at.map_or(true, |last| at >= last) {
                let result = self
                    .sample(
                        db,
                        &settings,
                        Sample {
                            at,
                            permissions,
                            revision,
                            boundary,
                            secondary: poll && plan.secondary,
                        },
                        &mut state,
                        &mut obs,
                    )
                    .await;
                match result {
                    Ok(Some(count)) => {
                        frames = count;
                        committed = count > 0;
                    }
                    Ok(None) => {
                        return TickReport {
                            state_changed: false,
                            permissions_changed,
                            frames: 0,
                        }
                    }
                    Err(error) => return self.failed(error, now, poll, permissions_changed),
                }
            }
            if !committed {
                self.reset_buffers();
                let current = self.platform.permissions();
                permissions_changed |= self.shared.set_permissions(current);
                if current != permissions
                    || self.shared.generation.load(Ordering::SeqCst) != generation
                {
                    state = self.gate(&self.shared.settings(), current);
                    obs = Observation::blocked(&state);
                }
                obs.reduced = self.reduced;
                if let Err(error) = self.record_empty(db, at, obs).await {
                    return self.failed(error, now, poll, permissions_changed);
                }
            }
            if let Err(error) = self
                .record_pause_transition(db, state.pause_reason(), at)
                .await
            {
                return self.failed(error, now, poll, permissions_changed);
            }
            self.interrupted = None;
            self.retry = Retry::default();
            if poll && plan.retention {
                if let Err(error) = db.sweep(now, &settings).await {
                    return self.failed(error, now, poll, permissions_changed);
                }
            }
            match db.processing_cursor(super::store::TIMELINE_CONSUMER).await {
                Ok(cursor) => processed = cursor.last_frame_at,
                Err(error) => return self.failed(error, now, poll, permissions_changed),
            }
            match health::today(db, at).await {
                Ok(value) => coverage = Some(value),
                Err(error) => return self.failed(error, now, poll, permissions_changed),
            }
        } else {
            self.reset_buffers();
        }
        self.last_at = Some(self.last_at.map_or(at, |last| last.max(at)));
        let mut progress = lock(&self.shared.progress);
        let changed = progress.snapshot.reason != obs.reason
            || progress.snapshot.effective_level != obs.level
            || progress.snapshot.reduced_quality != self.reduced;
        if poll {
            progress.snapshot.last_tick_at = Some(timestamp(self.clock.now_utc()));
            progress.last_completed = Instant::now();
            progress.expecting = !matches!(
                state,
                CaptureState::NeedsPermissions { .. }
                    | CaptureState::KeyMissing
                    | CaptureState::Error { .. }
            );
            progress.stalled = false;
        }
        progress.snapshot.reason = obs.reason;
        progress.snapshot.effective_level = obs.level;
        progress.snapshot.reduced_quality = self.reduced;
        if store.is_some() {
            progress.snapshot.coverage = coverage;
        }
        progress.snapshot.processed_through = processed;
        TickReport {
            state_changed: self.shared.set_state(state) || changed,
            permissions_changed,
            frames,
        }
    }

    fn gate(&self, settings: &ActivitySettings, permissions: PermissionSnapshot) -> CaptureState {
        let state = evaluate_for(
            &GateInputs {
                enabled: settings.enabled,
                store: StoreStatus::Ready,
                permissions,
                manual_pause: self.shared.manual_pause(),
                within_work_hours: within_work_hours(&settings.work_hours, self.clock.now_local()),
                low_disk: self.low_disk,
                protected_video: false,
            },
            settings,
        );
        if state == CaptureState::Active && lock(&self.shared.boundaries).blocked != 0 {
            CaptureState::Locked
        } else {
            state
        }
    }

    fn failed(
        &mut self,
        error: StoreError,
        now: DateTime<Utc>,
        poll: bool,
        permissions_changed: bool,
    ) -> TickReport {
        self.reset_buffers();
        self.interrupted = Some("storage");
        self.retry.fail(&error, now);
        let vault = matches!(error, StoreError::Keychain(_));
        let key = matches!(error, StoreError::KeyMissing | StoreError::KeyRejected);
        let state = if key {
            CaptureState::KeyMissing
        } else if vault {
            CaptureState::Error {
                message: "key".into(),
            }
        } else {
            CaptureState::Error {
                message: "storage".into(),
            }
        };
        let mut slot = lock(&self.shared.slot);
        slot.status = if vault {
            StoreStatus::Failed("key".into())
        } else if key {
            StoreStatus::KeyMissing
        } else {
            StoreStatus::Failed("storage".into())
        };
        if slot.store.as_ref().is_some_and(|s| s.pool().is_closed()) {
            slot.store = None;
        }
        drop(slot);
        let mut progress = lock(&self.shared.progress);
        if poll {
            progress.snapshot.last_tick_at = Some(timestamp(now));
            progress.last_completed = Instant::now();
        }
        progress.expecting = false;
        progress.snapshot.reason = Observation::blocked(&state).reason;
        progress.snapshot.effective_level = None;
        progress.snapshot.coverage = None;
        TickReport {
            state_changed: self.shared.set_state(state),
            permissions_changed,
            frames: 0,
        }
    }

    async fn ensure_store(&mut self, now: DateTime<Utc>) -> Result<(), StoreError> {
        if self.shared.store().is_some() {
            lock(&self.shared.slot).status = StoreStatus::Ready;
            return Ok(());
        }
        let db = ActivityStore::open(&self.db_path, self.keys.as_ref()).await?;
        self.interrupted.get_or_insert("unknown");
        db.close_open_pauses(now).await?;
        self.open_pause = None;
        if let Some(latest) = db.latest_frame_at().await? {
            if let Some(previous) = super::store::parse_time(&latest) {
                self.last_at = Some(previous);
            }
        }
        let mut slot = lock(&self.shared.slot);
        *lock(&self.shared.saved) = SavedFrame::Pending;
        slot.store = Some(db);
        slot.status = StoreStatus::Ready;
        Ok(())
    }

    fn legacy_end(&self) -> Option<i64> {
        self.interrupted?;
        self.shared
            .last_frame_at()
            .and_then(|s| super::store::parse_time(&s))
            .map(|t| t.timestamp_millis())
    }

    async fn record_empty(
        &self,
        db: &ActivityStore,
        at: DateTime<Utc>,
        obs: Observation,
    ) -> Result<(), StoreError> {
        let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
        health::record(&mut tx, at, obs, self.interrupted, self.legacy_end()).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn record_pause_transition(
        &mut self,
        store: &ActivityStore,
        desired: Option<PauseReason>,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        if let Some((id, reason)) = self.open_pause {
            if Some(reason) == desired {
                return Ok(());
            }
            store.close_pause(id, now).await?;
            self.open_pause = None;
        }
        if let Some(reason) = desired {
            self.open_pause = Some((store.open_pause(reason, now).await?, reason));
        }
        Ok(())
    }

    fn window_text(
        &mut self,
        window: &WindowDescriptor,
        settings: &ActivitySettings,
        level: CaptureLevel,
        sample: &Sample,
        secondary: bool,
    ) -> (TextSource, Option<String>) {
        if level != CaptureLevel::Intelligent || !settings.capture_fields.text {
            return (TextSource::None, None);
        }
        if let Some(text) = self
            .platform
            .accessibility_text(window)
            .filter(|text| meaningful_chars(text) >= MIN_ACCESSIBILITY_CHARS)
        {
            return (TextSource::Accessibility, Some(text));
        }
        if settings.capture_fields.ocr
            && self.still_allowed(settings, sample)
            && self.platform.permissions().screen_recording.is_granted()
            && (if secondary {
                self.platform.secondary_windows().contains(window)
            } else {
                self.platform.describe_focus(true).as_ref() == Some(window)
            })
        {
            if let Some(text) = self
                .platform
                .ocr_text(window)
                .filter(|text| !text.trim().is_empty())
            {
                return (TextSource::Ocr, Some(text));
            }
        }
        (TextSource::None, None)
    }

    fn still_allowed(&self, settings: &ActivitySettings, sample: &Sample) -> bool {
        self.shared.revision.load(Ordering::SeqCst) == sample.revision
            && self.platform.permissions() == sample.permissions
            && self.gate(settings, sample.permissions) == CaptureState::Active
    }

    async fn sample(
        &mut self,
        db: &ActivityStore,
        settings: &ActivitySettings,
        sample: Sample,
        state: &mut CaptureState,
        obs: &mut Observation,
    ) -> Result<Option<usize>, StoreError> {
        let Sample {
            at,
            permissions,
            boundary,
            secondary,
            ..
        } = sample;
        let ax = permissions.accessibility.is_granted();
        let Some(window) = self.platform.describe_focus(ax) else {
            return Ok(Some(0));
        };
        if is_lock_window(&window) {
            *state = CaptureState::Locked;
            *obs = Observation::blocked(state);
            return Ok(Some(0));
        }
        if let Some(Change::Focus(pid, id)) = boundary.map(|b| b.change) {
            if window.pid != pid || id.is_some() && id != window.window_id {
                self.lose_boundary();
                return Ok(Some(0));
            }
        }
        if settings.pause_on_protected_video
            && is_protected_video(&window.app_name, window.browser_url.as_deref())
        {
            *state = CaptureState::Paused {
                reason: PauseReason::ProtectedVideo,
            };
            *obs = Observation::blocked(state);
            return Ok(Some(0));
        }
        let allowed = eligible(&window, settings, self.own_pid, ax);
        let CaptureDecision::Allowed(level) = resolve_level(settings, &permissions, allowed) else {
            obs.reason = "excluded";
            return Ok(Some(0));
        };
        let key = WindowEpoch::of(&window);
        let same = self.epoch.as_ref() == Some(&key);
        if same && boundary.is_some() {
            return Ok(None);
        }
        if same && self.last_event_frame == Some(at) {
            // The event already committed this exact sample. The periodic
            // cycle still completed, even though there is no second write.
            let mut progress = lock(&self.shared.progress);
            progress.snapshot.last_tick_at = Some(timestamp(at));
            progress.last_completed = Instant::now();
            progress.expecting = true;
            return Ok(None);
        }
        let rich = level == CaptureLevel::Intelligent;
        let contextual = level >= CaptureLevel::Contextual;
        let fields = &settings.capture_fields;
        if !self.still_allowed(settings, &sample) {
            return Ok(Some(0));
        }
        let want_input = rich && settings.input_events && permissions.input_monitoring.is_granted();
        if want_input != self.input_capture_on {
            self.platform.set_input_capture(want_input);
            self.input_capture_on = want_input;
        }
        let raw = self.platform.drain_input_events();
        let clipboard = if same && rich && fields.clipboard && boundary.is_none() {
            self.platform.clipboard_text_if_changed()
        } else {
            self.platform.discard_clipboard();
            None
        };
        let input_idle_ms = self.platform.system_idle_ms();
        if !self.still_allowed(settings, &sample) {
            return Ok(Some(0));
        }
        let (text_source, text) = if boundary.is_none() {
            self.window_text(&window, settings, level, &sample, false)
        } else {
            (TextSource::None, None)
        };
        let document = if contextual
            && fields.document
            && window.browser_url.is_none()
            && self.still_allowed(settings, &sample)
        {
            self.platform.document_reference(&window)
        } else {
            None
        };
        let frame = NewFrame {
            captured_at: at,
            app_name: window.app_name.clone(),
            bundle_id: window.bundle_id.clone(),
            window_title: window
                .window_title
                .clone()
                .filter(|_| contextual && fields.title),
            browser_url: window
                .browser_url
                .as_deref()
                .filter(|_| contextual && fields.url)
                .and_then(clean_link),
            text_source,
            text,
            input_idle_ms,
        };
        let mut others = Vec::new();
        if secondary && rich && self.still_allowed(settings, &sample) {
            for other in self.platform.secondary_windows() {
                if !eligible(&other, settings, self.own_pid, ax)
                    || !self.still_allowed(settings, &sample)
                {
                    continue;
                }
                let (source, text) = self.window_text(&other, settings, level, &sample, true);
                let rechecked = self.platform.secondary_windows();
                if !rechecked.contains(&other) {
                    continue;
                }
                let secondary = NewSecondaryFrame {
                    captured_at: at,
                    display_id: other.display_id,
                    app_name: other.app_name.clone(),
                    bundle_id: other.bundle_id.clone(),
                    window_title: other.window_title.clone().filter(|_| fields.title),
                    browser_url: other
                        .browser_url
                        .as_deref()
                        .filter(|_| fields.url)
                        .and_then(clean_link),
                    text_source: source,
                    text,
                };
                others.push((other, secondary));
            }
        }
        let mut events = Vec::new();
        if contextual {
            let mut filter_window = window.clone();
            filter_window.window_title.clone_from(&frame.window_title);
            events.extend(self.focus.observe(&filter_window, at));
        }
        if same && rich && boundary.is_none() {
            let app = Some(window.app_name.as_str());
            if want_input {
                events.extend(normalize_input(&raw, app));
            }
            if let Some(text) = clipboard {
                events.extend(clipboard_event(&text, app, at));
            }
        }
        let mut parallel = self.parallel.clone();
        if boundary.is_none() && self.still_allowed(settings, &sample) {
            parallel.sample(
                &mut self.platform,
                settings,
                self.own_pid,
                at.timestamp_millis(),
                permissions,
            );
        }
        // Recheck the volume after native reads. The periodic check may
        // predate a full disk, especially after a slow OCR operation.
        let directory = self.db_path.parent().unwrap_or(&self.db_path);
        self.low_disk = low_disk_next(self.low_disk, self.platform.free_disk_bytes(directory));
        if self.low_disk {
            *state = CaptureState::Paused {
                reason: PauseReason::LowDisk,
            };
            *obs = Observation::blocked(state);
            return Ok(Some(0));
        }
        let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await?;
        if self.platform.describe_focus(ax).as_ref() != Some(&window)
            || !self.still_allowed(settings, &sample)
        {
            tx.rollback().await?;
            return Ok(Some(0));
        }
        let id = ActivityStore::frame_on(&mut tx, &frame).await?;
        if let Some((reference, root)) = document {
            sqlx::query::query("INSERT INTO frame_documents VALUES (?,?,?)")
                .bind(id)
                .bind(reference)
                .bind(root)
                .execute(&mut *tx)
                .await?;
        }
        ActivityStore::events_on(&mut tx, &events).await?;
        parallel.persist(&mut tx).await?;
        let mut count = 1;
        if !others.is_empty() {
            let current = self.platform.secondary_windows();
            for (window, secondary) in others {
                if current.contains(&window) {
                    ActivityStore::secondary_on(&mut tx, &secondary).await?;
                    count += 1;
                }
            }
        }
        let observation = Observation {
            reason: if level < settings.capture_level {
                "degraded"
            } else {
                "active"
            },
            level: Some(level),
            content: frame.text.is_some(),
            reduced: self.reduced,
        };
        health::record(
            &mut tx,
            at,
            observation,
            self.interrupted,
            self.legacy_end(),
        )
        .await?;
        if self.platform.describe_focus(ax).as_ref() != Some(&window)
            || !self.still_allowed(settings, &sample)
        {
            tx.rollback().await?;
            return Ok(Some(0));
        }
        tx.commit().await?;
        self.parallel = parallel;
        *obs = observation;
        self.shared.set_last_frame_at(at, sample.revision);
        self.epoch = Some(key);
        self.last_event_frame = boundary.map(|_| at);
        Ok(Some(count))
    }
}

#[derive(Clone, Copy)]
struct Sample {
    at: DateTime<Utc>,
    permissions: PermissionSnapshot,
    revision: u64,
    boundary: Option<Boundary>,
    secondary: bool,
}

pub(super) fn is_lock_window(window: &WindowDescriptor) -> bool {
    [
        "loginwindow",
        "screensaverengine",
        "lockapp",
        "lockapp.exe",
        "logonui",
        "logonui.exe",
    ]
    .iter()
    .any(|name| {
        window.app_name.eq_ignore_ascii_case(name)
            || window
                .bundle_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(name))
    })
}

/// Identity of the focused window (and page) for one capture interval.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WindowEpoch {
    pid: i32,
    window_id: Option<u32>,
    browser_url: Option<String>,
}

impl WindowEpoch {
    fn of(window: &WindowDescriptor) -> Self {
        Self {
            pid: window.pid,
            window_id: window.window_id,
            browser_url: window.browser_url.clone(),
        }
    }
}

fn meaningful_chars(text: &str) -> usize {
    text.chars().filter(|ch| !ch.is_whitespace()).count()
}

/// Runs `engine` forever on the calling thread: one tick, then sleep until
/// the next 2 s boundary or an explicit wake. `on_tick` observes each report.
pub fn run_capture_loop<P: ActivityPlatform>(
    mut engine: CaptureEngine<P>,
    tick: Duration,
    mut on_tick: impl FnMut(&TickReport),
) -> ! {
    let shared = Arc::clone(&engine.shared);
    let mut deadline = Instant::now();
    loop {
        let scheduled = shared.force_tick.swap(false, Ordering::SeqCst);
        if tauri::async_runtime::block_on(engine.process_boundaries()) {
            on_tick(&TickReport {
                state_changed: true,
                permissions_changed: false,
                frames: 0,
            });
        }
        let now = Instant::now();
        let due = engine
            .retry
            .due
            .is_some_and(|at| engine.clock.now_utc() >= at);
        if now >= deadline || scheduled || due {
            let report = tauri::async_runtime::block_on(engine.tick());
            on_tick(&report);
            deadline = now + tick;
        }
        let next = engine
            .retry
            .due
            .and_then(|at| (at - engine.clock.now_utc()).to_std().ok())
            .map_or(deadline, |wait| deadline.min(Instant::now() + wait));
        shared.wait_until(next);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::activity::key::MemoryKeyStore;
    use crate::activity::platform::{PermissionState, RawInputEvent};
    use crate::activity::settings::WorkHours;
    use crate::activity::store::{InputEventKind, ACTIVITY_DB_FILE};
    use chrono::{NaiveDate, TimeZone};
    use std::collections::VecDeque;
    use std::path::Path;

    #[derive(Default)]
    struct Calls {
        accessibility: Vec<String>,
        ocr: Vec<String>,
    }

    impl ActivityShared {
        fn push_boundary(&self, at: DateTime<Utc>, pid: Option<i32>, locked: Option<bool>) {
            self.enqueue(
                locked
                    .map(Change::Lock)
                    .unwrap_or(Change::Focus(pid.unwrap_or_default(), None)),
                Instant::now(),
                at,
            );
        }
    }
    pub(crate) struct FakePlatform {
        parallel_windows: Option<Vec<(WindowDescriptor, bool)>>,
        audio: (Option<Vec<i32>>, Option<Vec<i32>>),
        probes: (usize, usize),
        revoke_parallel: bool,
        revoke_on_read: bool,
        pub(crate) permissions: PermissionSnapshot,
        focused: Option<WindowDescriptor>,
        secondary: Vec<WindowDescriptor>,
        ax_text: Option<String>,
        ocr_text: Option<String>,
        clipboard: VecDeque<String>,
        input: Vec<RawInputEvent>,
        free_disk: Option<u64>,
        input_idle_ms: Option<u64>,
        calls: Arc<Mutex<Calls>>,
        input_capture: Arc<AtomicBool>,
        /// Scripted `focused_window` results, consumed before `focused`.
        focused_reads: VecDeque<Option<WindowDescriptor>>,
        /// Scripted `secondary_windows` results, consumed before `secondary`.
        secondary_reads: VecDeque<Vec<WindowDescriptor>>,
    }

    impl FakePlatform {
        pub(crate) fn granted() -> Self {
            Self {
                permissions: PermissionSnapshot {
                    accessibility: PermissionState::Granted,
                    screen_recording: PermissionState::Granted,
                    input_monitoring: PermissionState::Granted,
                },
                focused: Some(zed()),
                parallel_windows: None,
                audio: (None, None),
                probes: (0, 0),
                revoke_parallel: false,
                revoke_on_read: false,
                secondary: Vec::new(),
                ax_text: Some("fn main() { println!(\"hello activity\"); }".into()),
                ocr_text: Some("text read by vision".into()),
                clipboard: VecDeque::new(),
                input: Vec::new(),
                free_disk: Some(100 << 30),
                input_idle_ms: None,
                calls: Arc::default(),
                input_capture: Arc::default(),
                focused_reads: VecDeque::new(),
                secondary_reads: VecDeque::new(),
            }
        }
    }

    impl ActivityPlatform for FakePlatform {
        fn permissions(&self) -> PermissionSnapshot {
            self.permissions
        }
        fn request_permission(&self, _permission: ActivityPermission) {}
        fn focused_window(&mut self) -> Option<WindowDescriptor> {
            self.focused_reads
                .pop_front()
                .unwrap_or_else(|| self.focused.clone())
        }
        fn system_idle_ms(&self) -> Option<u64> {
            self.input_idle_ms
        }
        fn parallel_windows(&mut self) -> Option<Vec<(WindowDescriptor, bool)>> {
            self.probes.0 += 1;
            self.parallel_windows.clone()
        }
        fn audio_activity(&mut self) -> super::super::parallel::AudioActivity {
            self.probes.1 += 1;
            if self.revoke_parallel {
                self.permissions.screen_recording = PermissionState::Denied;
            }
            super::super::parallel::AudioActivity {
                output: self.audio.0.clone(),
                microphone: self.audio.1.clone(),
            }
        }
        fn audio_windows(&mut self, _: &[i32]) -> Vec<WindowDescriptor> {
            self.parallel_windows
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.0)
                .collect()
        }
        fn secondary_windows(&mut self) -> Vec<WindowDescriptor> {
            self.secondary_reads
                .pop_front()
                .unwrap_or_else(|| self.secondary.clone())
        }
        fn accessibility_text(&mut self, window: &WindowDescriptor) -> Option<String> {
            lock(&self.calls)
                .accessibility
                .push(window.app_name.clone());
            if self.revoke_on_read {
                self.permissions.screen_recording = PermissionState::Denied;
            }
            self.ax_text.clone()
        }
        fn ocr_text(&mut self, window: &WindowDescriptor) -> Option<String> {
            lock(&self.calls).ocr.push(window.app_name.clone());
            self.ocr_text.clone()
        }
        fn clipboard_text_if_changed(&mut self) -> Option<String> {
            self.clipboard.pop_front()
        }
        fn document_reference(&mut self, _: &WindowDescriptor) -> Option<(String, Option<String>)> {
            Some(("/proof/example.rs".into(), None))
        }
        fn discard_clipboard(&mut self) {
            self.clipboard.clear();
        }
        fn set_input_capture(&mut self, enabled: bool) {
            self.input_capture.store(enabled, Ordering::SeqCst);
        }
        fn drain_input_events(&mut self) -> Vec<RawInputEvent> {
            std::mem::take(&mut self.input)
        }
        fn free_disk_bytes(&self, _path: &Path) -> Option<u64> {
            self.free_disk
        }
    }

    struct FixedClock(DateTime<Utc>, NaiveDateTime);

    impl Clock for FixedClock {
        fn now_utc(&self) -> DateTime<Utc> {
            self.0
        }
        fn now_local(&self) -> NaiveDateTime {
            self.1
        }
    }

    fn zed() -> WindowDescriptor {
        WindowDescriptor {
            pid: 100,
            app_name: "Zed".into(),
            bundle_id: Some("dev.zed.Zed".into()),
            window_title: Some("main.rs - clovy".into()),
            window_id: Some(9),
            ..WindowDescriptor::default()
        }
    }

    fn chrome(url: &str) -> WindowDescriptor {
        WindowDescriptor {
            pid: 200,
            app_name: "Google Chrome".into(),
            bundle_id: Some("com.google.Chrome".into()),
            window_title: Some("Page".into()),
            browser_url: Some(url.into()),
            window_id: Some(10),
            ..WindowDescriptor::default()
        }
    }

    fn enabled_settings() -> ActivitySettings {
        ActivitySettings {
            enabled: true,
            ignored_domains: vec!["youtube.com".into()],
            ..ActivitySettings::default()
        }
    }

    pub(crate) struct Harness {
        _dir: tempfile::TempDir,
        pub(crate) engine: CaptureEngine<FakePlatform>,
        pub(crate) shared: Arc<ActivityShared>,
        keys: Arc<MemoryKeyStore>,
        calls: Arc<Mutex<Calls>>,
    }

    impl Harness {
        pub(crate) fn new(platform: FakePlatform, settings: ActivitySettings) -> Self {
            // Tuesday 2026-09-29 10:00 local.
            let local = NaiveDate::from_ymd_opt(2026, 9, 29)
                .unwrap()
                .and_hms_opt(10, 0, 0)
                .unwrap();
            Self::at(platform, settings, local)
        }

        fn at(platform: FakePlatform, settings: ActivitySettings, local: NaiveDateTime) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let shared = Arc::new(ActivityShared::new(settings));
            let keys = Arc::new(MemoryKeyStore::default());
            let calls = Arc::clone(&platform.calls);
            let engine = CaptureEngine::new(
                platform,
                Arc::clone(&shared),
                keys.clone(),
                dir.path().join(ACTIVITY_DB_FILE),
                Box::new(FixedClock(
                    Utc.with_ymd_and_hms(2026, 9, 29, 13, 0, 0).unwrap(),
                    local,
                )),
                1,
            );
            Self {
                _dir: dir,
                engine,
                shared,
                keys,
                calls,
            }
        }

        fn store(&self) -> ActivityStore {
            self.shared.store().expect("store open")
        }

        pub(crate) async fn frames(&self) -> Vec<crate::activity::store::StoredFrame> {
            self.store().frames_after(0, 100).await.unwrap()
        }

        async fn events(&self) -> Vec<crate::activity::store::StoredInputEvent> {
            let from = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
            let to = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
            self.store().input_events_between(from, to).await.unwrap()
        }
    }

    #[tokio::test]
    async fn precision_one_sample_has_no_duration_and_system_boundaries_prove_absence() {
        use crate::activity::timeline::{etl, timeline_view};
        for change in [Change::Sleep(true), Change::Lock(true)] {
            let mut settings = enabled_settings();
            settings.audio_activity = true;
            let mut platform = FakePlatform::granted();
            platform.parallel_windows = Some(vec![(zed(), true)]);
            platform.audio = (Some(vec![100]), Some(vec![]));
            let mut h = Harness::new(platform, settings.clone());
            let start = h.engine.clock.now_utc();
            h.engine.tick().await;
            h.advance(2000);
            h.shared
                .enqueue(change, Instant::now(), h.engine.clock.now_utc());
            h.engine.process_boundaries().await;
            h.advance(720_000);
            let now = h.engine.clock.now_utc();
            let store = h.store();
            etl::run_pass(&store, now, &[]).await.unwrap();
            let view = timeline_view(&store, &settings, start, now, now)
                .await
                .unwrap();
            assert_eq!(view.stats.away_ms, 720_000);
            assert_eq!(view.stats.idle_ms, 0);
            assert_eq!(view.report.coverage.eligible_ms, 2_000);
            let signal = view
                .report
                .parallel
                .iter()
                .find(|v| v.signal == "output")
                .expect("one observation is still evidence");
            assert_eq!(signal.app_name, "Zed");
            assert_eq!(signal.start_ms, signal.end_ms);
            assert_eq!(view.report.meeting_ms, 0);
            assert_eq!(h.engine.platform.probes, (0, 1));
        }
    }
    #[tokio::test]
    async fn precision_parallel_opt_in_reports_missing_device_without_audio() {
        use sqlx::{query::query, row::Row};
        let mut value = serde_json::to_value(enabled_settings()).unwrap();
        value["audioActivity"] = true.into();
        let mut h = Harness::new(
            FakePlatform::granted(),
            serde_json::from_value(value).unwrap(),
        );
        h.engine.tick().await;
        let db = h.store();
        let rows = query("SELECT signal,state,app_name FROM parallel_intervals ORDER BY signal")
            .fetch_all(db.pool())
            .await
            .unwrap_or_default();
        let states: Vec<(String, String, String)> = rows
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect();
        assert_eq!(
            states,
            vec![
                ("microphone".into(), "unavailable".into(), "".into()),
                ("output".into(), "unavailable".into(), "".into())
            ]
        );
    }
    #[tokio::test]
    async fn precision_parallel_cadence_identity_and_revocation() {
        use sqlx::{query::query, row::Row};
        let mut p = FakePlatform::granted();
        let mut hidden = zed();
        hidden.app_name = "Dictation".into();
        hidden.pid = 300;
        hidden.bundle_id = Some("test.dictation".into());
        let mut ignored = hidden.clone();
        ignored.app_name = "Secret".into();
        ignored.bundle_id = Some("test.secret".into());
        ignored.pid = 301;
        let mut private = zed();
        private.private_window = true;
        private.app_name = "Private".into();
        private.pid = 302;
        let browser = chrome("https://youtube.com");
        p.parallel_windows = Some(vec![
            (zed(), true),
            (zed(), true),
            (hidden, false),
            (ignored, true),
            (browser, true),
            (private, true),
        ]);
        p.audio = (Some(vec![100, 100, 301, 302, 200]), Some(vec![300, 301]));
        let mut settings = enabled_settings();
        settings.ignored_apps.push("Secret".into());
        let mut h = Harness::new(p, settings.clone());
        h.engine.tick().await;
        assert_eq!(h.engine.platform.probes, (0, 0));
        settings.window_visibility = true;
        settings.audio_activity = true;
        h.shared.set_settings(settings.clone());
        let start = h.engine.clock.now_utc();
        for _ in 0..10 {
            h.advance(2000);
            h.engine.tick().await;
        }
        assert_eq!(h.engine.platform.probes, (2, 10));
        let db = h.store();
        let rows =
            query("SELECT app_name,signal,state FROM parallel_intervals ORDER BY signal,app_name")
                .fetch_all(db.pool())
                .await
                .unwrap();
        let states: Vec<(String, String, String)> = rows
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect();
        assert_eq!(
            states,
            [
                ("Dictation", "microphone", "active"),
                ("Zed", "output", "active"),
                ("Dictation", "visibility", "hidden"),
                ("Zed", "visibility", "visible")
            ]
            .map(|(a, s, v)| (a.to_owned(), s.to_owned(), v.to_owned()))
        );
        let now = h.engine.clock.now_utc();
        use crate::activity::timeline::{etl, timeline_view};
        etl::run_pass(&db, now, &[]).await.unwrap();
        let view = timeline_view(&db, &settings, start, now, now)
            .await
            .unwrap();
        assert_eq!(view.sessions.len(), 1);
        assert_eq!(view.report.meeting_ms, 0);
        assert_eq!(view.report.interaction_ms, 0);
        assert_eq!(view.report.agent_ms, None);
        assert!(view
            .report
            .parallel
            .iter()
            .any(|v| v.app_name == "Dictation"));
        settings.ignored_apps.push("Dictation".into());
        h.shared.set_settings(settings.clone());
        h.advance(2000);
        h.engine.tick().await;
        let view = timeline_view(&db, &settings, start, now, now)
            .await
            .unwrap();
        assert!(!view
            .report
            .parallel
            .iter()
            .any(|v| v.app_name == "Dictation"));
        h.engine.platform.revoke_parallel = true;
        h.advance(2000);
        assert_eq!(h.engine.tick().await.frames, 0);
        let end: i64 = query("SELECT MAX(end_ms) FROM parallel_intervals")
            .fetch_one(db.pool())
            .await
            .unwrap()
            .get(0);
        assert!(end <= now.timestamp_millis() + 2000);
        let columns: Vec<String> = query("PRAGMA table_info(parallel_intervals)")
            .fetch_all(db.pool())
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(1))
            .collect();
        assert_eq!(
            columns,
            [
                "id",
                "start_ms",
                "end_ms",
                "app_name",
                "bundle_id",
                "signal",
                "state"
            ]
        );
    }
    #[tokio::test]
    async fn capture_turned_off_touches_nothing() {
        let settings = ActivitySettings {
            enabled: false,
            ..ActivitySettings::default()
        };
        let mut harness = Harness::new(FakePlatform::granted(), settings);
        harness.engine.tick().await;
        assert_eq!(harness.shared.state(), CaptureState::Off);
        assert!(harness.shared.store().is_none());
        assert!(harness.keys.current().is_none(), "no key minted while off");
        assert!(lock(&harness.calls).accessibility.is_empty());
    }

    #[tokio::test]
    async fn without_permissions_nothing_is_captured() {
        let mut platform = FakePlatform::granted();
        platform.permissions.accessibility = PermissionState::Denied;
        platform.permissions.screen_recording = PermissionState::NotDetermined;
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        assert_eq!(
            harness.shared.state(),
            CaptureState::NeedsPermissions {
                missing: vec![
                    ActivityPermission::Accessibility,
                    ActivityPermission::ScreenRecording
                ]
            }
        );
        assert!(harness.frames().await.is_empty());
        assert!(lock(&harness.calls).accessibility.is_empty());
    }

    #[tokio::test]
    async fn accessibility_frame_records_app_title_and_source() {
        let mut harness = Harness::new(FakePlatform::granted(), enabled_settings());
        let report = harness.engine.tick().await;
        assert_eq!(harness.shared.state(), CaptureState::Active);
        assert_eq!(report.frames, 1);
        let frames = harness.frames().await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].app_name, "Zed");
        assert_eq!(frames[0].window_title.as_deref(), Some("main.rs - clovy"));
        assert_eq!(frames[0].text_source, TextSource::Accessibility);
        assert!(
            lock(&harness.calls).ocr.is_empty(),
            "no OCR when AX has text"
        );
        assert!(harness.shared.last_frame_at().is_some());
    }

    #[tokio::test]
    async fn tick_persists_system_idle_without_input_monitoring() {
        let mut platform = FakePlatform::granted();
        platform.permissions.input_monitoring = PermissionState::Denied;
        platform.input_idle_ms = Some(500);
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        let frames = harness.frames().await;
        assert_eq!(frames.len(), 1);
        let exported = serde_json::to_value(&frames[0]).unwrap();
        assert_eq!(exported["inputIdleMs"], serde_json::json!(500));
        assert!(!harness.engine.input_capture_on);
        assert!(harness
            .events()
            .await
            .iter()
            .all(|event| { !matches!(event.kind, InputEventKind::Click | InputEventKind::Key) }));
    }

    #[tokio::test]
    async fn tick_keeps_capturing_when_system_idle_is_unavailable() {
        let mut harness = Harness::new(FakePlatform::granted(), enabled_settings());
        harness.engine.tick().await;
        let frames = harness.frames().await;
        assert_eq!(frames.len(), 1);
        let exported = serde_json::to_value(&frames[0]).unwrap();
        assert_eq!(exported["inputIdleMs"], serde_json::Value::Null);
        assert_eq!(frames[0].app_name, "Zed");
    }

    #[tokio::test]
    async fn empty_accessibility_text_falls_back_to_ocr() {
        let mut platform = FakePlatform::granted();
        platform.ax_text = Some("Close Minimize".into());
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        let frames = harness.frames().await;
        assert_eq!(frames[0].text_source, TextSource::Ocr);
        assert_eq!(frames[0].text.as_deref(), Some("text read by vision"));
    }

    #[tokio::test]
    async fn ignored_domain_and_private_windows_are_never_read() {
        let mut platform = FakePlatform::granted();
        platform.focused = Some(chrome("https://www.youtube.com/watch?v=1"));
        platform.clipboard.push_back("copied on youtube".into());
        platform.input = vec![RawInputEvent::Click { at: Utc::now() }];
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        assert!(harness.frames().await.is_empty());
        assert!(harness.events().await.is_empty());

        let mut private = chrome("https://example.com");
        private.private_window = true;
        harness.engine.platform.focused = Some(private);
        harness.engine.tick().await;
        assert!(harness.frames().await.is_empty());
        let calls = lock(&harness.calls);
        assert!(
            calls.accessibility.is_empty() && calls.ocr.is_empty(),
            "no AX and no OCR"
        );
    }

    #[tokio::test]
    async fn clovy_windows_are_excluded() {
        let mut platform = FakePlatform::granted();
        platform.focused = Some(WindowDescriptor {
            pid: 1,
            app_name: "Clovy".into(),
            ..WindowDescriptor::default()
        });
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        assert!(harness.frames().await.is_empty());
    }

    #[tokio::test]
    async fn manual_pause_stops_frames_and_records_one_pause() {
        let mut harness = Harness::new(FakePlatform::granted(), enabled_settings());
        harness.engine.tick().await;
        assert_eq!(harness.frames().await.len(), 1);

        harness.shared.set_manual_pause(true);
        harness.engine.tick().await;
        harness.engine.tick().await;
        assert_eq!(
            harness.shared.state(),
            CaptureState::Paused {
                reason: PauseReason::Manual
            }
        );
        assert_eq!(harness.frames().await.len(), 1, "no frames while paused");
        let from = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let to = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        let pauses = harness.store().pauses_between(from, to).await.unwrap();
        assert_eq!(pauses.len(), 1);
        assert_eq!(pauses[0].reason, PauseReason::Manual);
        assert!(pauses[0].ended_at.is_none());

        harness.shared.set_manual_pause(false);
        harness.engine.tick().await;
        assert_eq!(harness.frames().await.len(), 2);
        let pauses = harness.store().pauses_between(from, to).await.unwrap();
        assert!(pauses[0].ended_at.is_some());
    }

    #[tokio::test]
    async fn outside_work_hours_capture_pauses_with_reason() {
        let settings = ActivitySettings {
            work_hours: WorkHours {
                enabled: true,
                ..WorkHours::default()
            },
            ..enabled_settings()
        };
        // Tuesday 20:00.
        let local = NaiveDate::from_ymd_opt(2026, 9, 29)
            .unwrap()
            .and_hms_opt(20, 0, 0)
            .unwrap();
        let mut harness = Harness::at(FakePlatform::granted(), settings, local);
        harness.engine.tick().await;
        assert_eq!(
            harness.shared.state(),
            CaptureState::Paused {
                reason: PauseReason::WorkHours
            }
        );
        assert!(harness.frames().await.is_empty());
    }

    #[tokio::test]
    async fn low_disk_and_protected_video_pause_capture() {
        let mut platform = FakePlatform::granted();
        platform.free_disk = Some(100 << 20);
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        assert_eq!(
            harness.shared.state().pause_reason(),
            Some(PauseReason::LowDisk)
        );

        let mut platform = FakePlatform::granted();
        platform.focused = Some(chrome("https://www.netflix.com/watch/1"));
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        assert_eq!(
            harness.shared.state().pause_reason(),
            Some(PauseReason::ProtectedVideo)
        );
        assert!(harness.frames().await.is_empty());
    }

    #[tokio::test]
    async fn input_events_are_stored_without_content_and_clipboard_redacted() {
        let platform = FakePlatform::granted();
        let input_capture = Arc::clone(&platform.input_capture);
        let mut harness = Harness::new(platform, enabled_settings());
        // First tick opens the interval in Zed.
        harness.engine.tick().await;
        assert!(
            input_capture.load(Ordering::SeqCst),
            "tap started while active"
        );
        let now = Utc::now();
        harness.engine.platform.input = vec![
            RawInputEvent::Key {
                at: now,
                characters: Some("hunter2".into()),
            },
            RawInputEvent::Click { at: now },
        ];
        harness
            .engine
            .platform
            .clipboard
            .push_back("token ghp_1234567890abcdefghijABCDEFGHIJ123456".into());
        harness.engine.tick().await;
        let events = harness.events().await;
        let kinds: Vec<InputEventKind> = events.iter().map(|event| event.kind).collect();
        assert!(kinds.contains(&InputEventKind::AppSwitch));
        assert!(kinds.contains(&InputEventKind::Key));
        assert!(kinds.contains(&InputEventKind::Click));
        let clipboard = events
            .iter()
            .find(|event| event.kind == InputEventKind::Clipboard)
            .unwrap();
        assert!(!clipboard
            .clipboard_text
            .as_deref()
            .unwrap()
            .contains("ghp_1234567890abcdefghijABCDEFGHIJ123456"));
        assert!(events
            .iter()
            .filter(|event| event.kind != InputEventKind::Clipboard)
            .all(|event| event.clipboard_text.is_none()));

        harness.shared.set_manual_pause(true);
        harness.engine.tick().await;
        assert!(
            !input_capture.load(Ordering::SeqCst),
            "tap stopped while paused"
        );
    }

    #[tokio::test]
    async fn input_from_an_excluded_window_is_not_attributed_to_the_next_one() {
        let mut platform = FakePlatform::granted();
        platform.focused = Some(chrome("https://www.youtube.com/watch?v=1"));
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;

        // Typed and copied on the ignored site, then switched to Zed before
        // the next tick drained the buffer.
        let now = Utc::now();
        harness.engine.platform.input = vec![
            RawInputEvent::Key {
                at: now,
                characters: None,
            },
            RawInputEvent::Click { at: now },
        ];
        harness
            .engine
            .platform
            .clipboard
            .push_back("copied on the ignored site".into());
        harness.engine.platform.focused = Some(zed());
        harness.engine.tick().await;
        let kinds: Vec<InputEventKind> = harness
            .events()
            .await
            .iter()
            .map(|event| event.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![InputEventKind::AppSwitch],
            "only the switch itself"
        );
        assert_eq!(
            harness.frames().await.len(),
            1,
            "the Zed frame is still captured"
        );

        // Input made while Zed stays focused is kept.
        harness.engine.platform.input = vec![RawInputEvent::Click { at: now }];
        harness.engine.tick().await;
        assert!(harness
            .events()
            .await
            .iter()
            .any(|event| event.kind == InputEventKind::Click));
    }

    #[tokio::test]
    async fn browser_navigating_to_an_ignored_domain_while_read_is_discarded() {
        let mut platform = FakePlatform::granted();
        let allowed = chrome("https://example.com/");
        platform.focused = Some(allowed.clone());
        platform.focused_reads = VecDeque::from([
            Some(allowed.clone()),
            Some(chrome("https://www.youtube.com/watch?v=1")),
        ]);
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        assert!(
            harness.frames().await.is_empty(),
            "text read during navigation must not be stored under the old URL"
        );

        // A tab that became private, or a different window, is discarded too.
        let mut private = allowed.clone();
        private.private_window = true;
        harness.engine.platform.focused_reads =
            VecDeque::from([Some(allowed.clone()), Some(private)]);
        harness.engine.tick().await;
        let mut other_window = allowed.clone();
        other_window.window_id = Some(99);
        harness.engine.platform.focused_reads =
            VecDeque::from([Some(allowed.clone()), Some(other_window)]);
        harness.engine.tick().await;
        harness.engine.platform.focused_reads = VecDeque::from([Some(allowed.clone()), None]);
        harness.engine.tick().await;
        assert!(harness.frames().await.is_empty());

        // Unchanged page: stored.
        harness.engine.tick().await;
        let frames = harness.frames().await;
        assert_eq!(frames.len(), 1);
        assert_eq!(
            frames[0].browser_url.as_deref(),
            Some("https://example.com/")
        );
    }

    #[tokio::test]
    async fn secondary_browser_window_is_revalidated_before_storing() {
        let mut platform = FakePlatform::granted();
        let mut allowed = chrome("https://example.com/");
        allowed.display_id = Some(2);
        let mut navigated = allowed.clone();
        navigated.browser_url = Some("https://music.youtube.com/".into());
        platform.secondary_reads = VecDeque::from([vec![allowed.clone()], vec![navigated]]);
        let settings = ActivitySettings {
            secondary_monitors: true,
            ..enabled_settings()
        };
        let mut harness = Harness::new(platform, settings);
        harness.engine.tick().await;
        let from = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let to = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        assert!(harness
            .store()
            .secondary_frames_between(from, to)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn secondary_displays_are_sampled_only_when_enabled() {
        let mut platform = FakePlatform::granted();
        platform.secondary = vec![WindowDescriptor {
            pid: 300,
            app_name: "Slack".into(),
            window_id: Some(12),
            display_id: Some(2),
            ..WindowDescriptor::default()
        }];
        let mut harness = Harness::new(platform, enabled_settings());
        harness.engine.tick().await;
        let from = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let to = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        assert!(harness
            .store()
            .secondary_frames_between(from, to)
            .await
            .unwrap()
            .is_empty());

        harness.shared.set_settings(ActivitySettings {
            secondary_monitors: true,
            ..enabled_settings()
        });
        for _ in 0..5 {
            harness.engine.tick().await;
        }
        let secondary = harness
            .store()
            .secondary_frames_between(from, to)
            .await
            .unwrap();
        assert_eq!(secondary.len(), 1);
        assert_eq!(secondary[0].display_id, Some(2));
        // The focused session is untouched: one primary frame per tick.
        assert_eq!(harness.frames().await.len(), 6);
    }

    #[tokio::test]
    async fn saved_evidence_survives_disabled_restart_before_and_after_timeline_open() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        h.advance(2000);
        h.engine.tick().await;
        let saved = h.shared.last_frame_at().unwrap();
        h.shared.take_store().unwrap().close().await;
        let path = h.engine.db_path.clone();
        let before = std::fs::read(&path).unwrap();
        let mut settings = enabled_settings();
        settings.enabled = false;
        assert!(!settings.needs_store());
        h.shared = Arc::new(ActivityShared::new(settings.clone()));
        h.engine.shared = h.shared.clone();
        h.advance(1000);
        h.engine.tick().await;
        assert_eq!(h.shared.state(), CaptureState::Off);
        assert!(h.shared.store().is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(h.status()["lastStoredAt"], saved);
        assert!(h.status()["coverage"]["basicMs"].as_i64().unwrap() > 0);
        assert!(matches!(
            crate::activity::timeline::store_access(&h.runtime()).await,
            crate::activity::timeline::StoreAccess::Open(_)
        ));
        h.shared
            .restore_saved(&path, h.keys.as_ref(), h.engine.clock.now_utc())
            .await;
        assert_eq!(h.status()["lastStoredAt"], saved);
        h.engine.tick().await;
        assert_eq!(h.status()["lastFrameAt"], saved);
        assert_eq!(h.frames().await.len(), 2);
        settings.enabled = true;
        h.shared.set_manual_pause(true);
        h.shared.set_settings(settings.clone());
        h.engine.tick().await;
        assert_eq!(h.status()["lastStoredAt"], saved);
        settings.ignored_apps.push("Zed".into());
        h.shared.set_settings(settings.clone());
        h.engine.tick().await;
        assert!(h.status()["lastStoredAt"].is_null());
        assert!(h.status()["lastFrameAt"].is_null());
        settings.ignored_apps.clear();
        h.shared.set_settings(settings);
        h.engine.tick().await;
        assert_eq!(h.status()["lastStoredAt"], saved);
        h.advance(366 * 86400000);
        h.engine.tick().await;
        assert!(h.status()["lastStoredAt"].is_null());
    }

    #[tokio::test]
    async fn saved_evidence_does_not_initialize_or_repair_disabled_storage() {
        let mut settings = enabled_settings();
        settings.enabled = false;
        let mut h = Harness::new(FakePlatform::granted(), settings.clone());
        h.engine.tick().await;
        assert!(!h.engine.db_path.exists());
        assert!(h.keys.current().is_none());
        assert!(h.status()["lastStoredAt"].is_null());
        let other = Harness::new(FakePlatform::granted(), settings);
        assert!(!other.engine.db_path.exists());
        let db = ActivityStore::open(&h.engine.db_path, h.keys.as_ref())
            .await
            .unwrap();
        db.close().await;
        h.shared.retry_capture();
        h.engine.tick().await;
        assert_eq!(h.status()["storedUnavailable"], false);
        assert!(h.status()["lastStoredAt"].is_null());
        h.keys.delete().unwrap();
        h.shared.replace_store(None, StoreStatus::Ready);
        let before = std::fs::read(&h.engine.db_path).unwrap();
        h.engine.tick().await;
        assert_eq!(h.status()["storedUnavailable"], true);
        assert!(h.status()["lastStoredAt"].is_null());
        assert!(h.keys.current().is_none());
        assert_eq!(std::fs::read(&h.engine.db_path).unwrap(), before);
        assert!(!other.engine.db_path.exists());
    }

    #[tokio::test]
    async fn lost_key_blocks_capture_until_recreated() {
        let mut harness = Harness::new(FakePlatform::granted(), enabled_settings());
        harness.engine.tick().await;
        let store = harness.shared.take_store().unwrap();
        store.close().await;
        harness.keys.delete().unwrap();
        harness.shared.replace_store(None, StoreStatus::Ready);

        harness.engine.tick().await;
        assert_eq!(harness.shared.state(), CaptureState::KeyMissing);
        assert!(harness.shared.store().is_none());
    }
    #[tokio::test]
    async fn precision_boundary_event_poll_reconciliation_and_lock() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        let t = h.engine.clock.now_utc();
        h.engine.tick().await;
        let editor = zed();
        let browser = chrome("https://example.org");
        let mut count = 0;
        for (ms, target) in [(400, browser.clone()), (450, browser), (1000, editor)] {
            let instant = t + chrono::Duration::milliseconds(ms);
            h.engine.clock = Box::new(FixedClock(instant, instant.naive_utc()));
            h.engine.platform.focused = Some(target.clone());
            h.shared.push_boundary(instant, Some(target.pid), None);
            h.engine.process_boundaries().await;
            count += 1;
            assert_eq!(
                lock(&h.calls).accessibility.len(),
                1,
                "event {count} must not read text"
            );
        }
        h.advance(1000);
        h.engine.tick().await;
        let frames = h.frames().await;
        assert_eq!(
            frames
                .iter()
                .map(|f| f.app_name.as_str())
                .collect::<Vec<_>>(),
            vec!["Zed", "Google Chrome", "Zed", "Zed"]
        );
        assert_eq!(
            frames[1].captured_at,
            timestamp(t + chrono::Duration::milliseconds(400))
        );
        assert_eq!(
            frames[2].captured_at,
            timestamp(t + chrono::Duration::milliseconds(1000))
        );
        assert!(frames[1].text.is_none() && frames[2].text.is_none());
        assert_eq!(
            h.events()
                .await
                .iter()
                .filter(|e| e.kind == InputEventKind::AppSwitch)
                .count(),
            3
        );
        h.advance(500);
        h.shared
            .push_boundary(h.engine.clock.now_utc(), None, Some(true));
        h.engine.process_boundaries().await;
        h.advance(2000);
        h.engine.tick().await;
        assert_eq!(h.frames().await.len(), 4);
        assert_eq!(h.status()["reason"], "locked");
        use crate::activity::timeline::{db, etl};
        let at = h.engine.clock.now_utc();
        etl::run_pass(&h.store(), at, &[]).await.unwrap();
        let sessions = db::sessions_between(&h.store(), t, at).await.unwrap();
        assert_eq!(
            sessions.iter().map(|s| s.duration_ms).collect::<Vec<_>>(),
            [400, 600, 1500]
        );
        h.shared
            .push_boundary(h.engine.clock.now_utc(), None, Some(false));
        h.engine.process_boundaries().await;
        h.advance(2000);
        h.engine.tick().await;
        assert_eq!(h.shared.state(), CaptureState::Active);
    }

    #[tokio::test]
    async fn precision_boundary_late_or_overflow_never_rewinds_or_leaks_buffered_input() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        let t = h.engine.clock.now_utc();
        h.shared
            .push_boundary(t - chrono::Duration::seconds(3), Some(200), None);
        h.engine.process_boundaries().await;
        assert_eq!(h.status()["reducedQuality"], true);
        for _ in 0..500 {
            h.shared.push_boundary(t, Some(100), None);
        }
        h.engine.platform.input.push(RawInputEvent::Click { at: t });
        h.engine.platform.clipboard.push_back("excluded".into());
        h.engine.process_boundaries().await;
        h.advance(2000);
        h.engine.tick().await;
        assert_eq!(h.status()["reducedQuality"], true);
        assert_eq!(h.frames().await.len(), 2);
        assert!(h
            .events()
            .await
            .iter()
            .all(|e| e.kind == InputEventKind::AppSwitch));
    }
    #[tokio::test]
    async fn precision_levels_strip_links_and_respect_independent_fields_even_on_secondary() {
        let mut p = FakePlatform::granted();
        let url = "https://user:pass@example.org/sub?q=secret#fragment";
        p.focused = Some(chrome(url));
        p.secondary = vec![WindowDescriptor {
            display_id: Some(2),
            window_id: Some(11),
            ..chrome(url)
        }];
        let settings = serde_json::from_value(serde_json::json!({
            "secondaryMonitors":true, "captureFields":{"title":false,"text":false,"clipboard":false}
        }))
        .unwrap();
        let mut h = Harness::new(p, settings);
        h.engine.tick().await;
        h.advance(2000);
        h.engine.platform.clipboard.push_back("sensitive".into());
        h.engine.tick().await;
        let frames = h.frames().await;
        assert_eq!(frames.len(), 2);
        assert_eq!(
            frames[0].browser_url.as_deref(),
            Some("https://example.org/sub")
        );
        assert!(frames[0].window_title.is_none() && frames[0].text.is_none());
        let end = h.engine.clock.now_utc();
        let secondary = h
            .store()
            .secondary_frames_between(end - chrono::Duration::seconds(5), end)
            .await
            .unwrap();
        assert_eq!(
            secondary[0].browser_url.as_deref(),
            Some("https://example.org/sub")
        );
        assert!(secondary[0].text.is_none() && secondary[0].window_title.is_none());
        assert!(h.events().await.iter().all(|e| e.clipboard_text.is_none()));
        assert!(lock(&h.calls).accessibility.is_empty());
        assert!(lock(&h.calls).ocr.is_empty());
    }

    #[tokio::test]
    async fn precision_levels_continuity_does_not_bypass_known_or_uncertain_exclusions() {
        for win in [
            chrome("https://youtube.com"),
            chrome("https://netflix.com"),
            chrome("https://example.org"),
            WindowDescriptor {
                private_window: true,
                ..zed()
            },
            WindowDescriptor {
                app_name: "Terminal".into(),
                ..zed()
            },
        ] {
            let mut p = FakePlatform::granted();
            p.focused = Some(win);
            p.permissions.accessibility = PermissionState::Denied;
            p.secondary = vec![zed()];
            let settings=serde_json::from_value(serde_json::json!({
                "allowContinuity":true,"secondaryMonitors":true,"ignoredApps":["Terminal"],"ignoredDomains":["youtube.com"]
            })).unwrap();
            let mut h = Harness::new(p, settings);
            h.engine.tick().await;
            assert!(h.frames().await.is_empty());
            assert!(h.events().await.is_empty());
            let end = h.engine.clock.now_utc();
            assert!(h
                .store()
                .secondary_frames_between(
                    end - chrono::Duration::seconds(1),
                    end + chrono::Duration::seconds(1)
                )
                .await
                .unwrap()
                .is_empty());
            assert!(lock(&h.calls).accessibility.is_empty());
            assert!(lock(&h.calls).ocr.is_empty());
        }
    }

    #[tokio::test]
    async fn precision_health_coverage_counts_only_confirmed_intervals_and_real_content() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        h.advance(2000);
        h.engine.platform.ax_text = None;
        h.engine.platform.ocr_text = None;
        h.engine.tick().await;
        h.advance(2000);
        h.shared.set_manual_pause(true);
        h.engine.tick().await;
        h.advance(2000);
        h.engine.tick().await;
        let status = h.status();
        assert_eq!(status["coverage"]["basicMs"], 4000);
        assert_eq!(status["coverage"]["contentMs"], 2000);
        assert_eq!(
            status["coverage"]["eligibleMs"],
            h.engine
                .clock
                .now_utc()
                .with_timezone(&Local)
                .time()
                .signed_duration_since(chrono::NaiveTime::MIN)
                .num_milliseconds()
                - 2000
        );
    }

    #[tokio::test]
    async fn precision_health_transient_busy_waits_and_does_not_cache_a_failed_frame() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        let db = h.store();
        db.close().await;
        h.advance(2000);
        h.engine.tick().await;
        assert!(matches!(h.shared.state(), CaptureState::Error { .. }));
        h.advance(1999);
        h.engine.tick().await;
        assert!(matches!(h.shared.state(), CaptureState::Error { .. }));
        h.advance(1);
        h.engine.tick().await;
        assert_eq!(h.shared.state(), CaptureState::Active);
        assert_eq!(h.frames().await.len(), 2);
    }
    impl Harness {
        fn runtime(&self) -> crate::activity::ActivityRuntime {
            crate::activity::ActivityRuntime {
                shared: self.shared.clone(),
                keys: self.keys.clone(),
                db_path: self.engine.db_path.clone(),
                data_dir: self._dir.path().into(),
                settings_path: self._dir.path().join("synthetic.json"),
            }
        }
        fn status(&self) -> serde_json::Value {
            serde_json::to_value(crate::activity::status_of(Some(&self.runtime()))).unwrap()
        }

        fn advance(&mut self, ms: i64) {
            let dt = chrono::Duration::milliseconds(ms);
            self.engine.clock = Box::new(FixedClock(
                self.engine.clock.now_utc() + dt,
                self.engine.clock.now_local() + dt,
            ));
        }
    }

    #[tokio::test]
    async fn precision_health_recovery_reopens_expected_progress_after_pause() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.shared.set_manual_pause(true);
        h.engine.tick().await;
        let now = Instant::now();
        assert!(!h.shared.observe_progress(now, true));
        h.shared.set_manual_pause(false);
        assert!(h
            .shared
            .observe_progress(now + Duration::from_secs(60), true));
    }

    #[test]
    fn precision_health_retries_only_transient_storage_errors() {
        let mut retry = Retry::default();
        let mut now = Utc::now();
        for elapsed in [2, 5, 15, 60, 60] {
            retry.fail(&StoreError::Sql(sqlx::Error::PoolTimedOut), now);
            now += chrono::Duration::seconds(elapsed);
            assert_eq!(retry.due, Some(now));
        }
        for error in [StoreError::KeyMissing, StoreError::KeyRejected] {
            retry.fail(&error, now);
            assert_eq!(retry.due, None);
        }
    }

    #[tokio::test]
    async fn precision_levels_unknown_identity_and_domain_aliases_discard_every_source() {
        for unknown in [
            WindowDescriptor {
                window_id: None,
                ..zed()
            },
            chrome("https://YouTube.com./personal"),
        ] {
            let mut platform = FakePlatform::granted();
            platform.focused = Some(unknown);
            let mut h = Harness::new(platform, enabled_settings());
            h.engine.tick().await;
            assert!(h.frames().await.is_empty());
            assert!(h.events().await.is_empty());
            assert!(lock(&h.calls).accessibility.is_empty());
        }
    }

    #[tokio::test]
    async fn precision_levels_document_is_explicit_local_and_transactional() {
        use sqlx::{query::query, row::Row};
        let mut settings = enabled_settings();
        settings.capture_level = CaptureLevel::Contextual;
        let mut h = Harness::new(FakePlatform::granted(), settings.clone());
        h.engine.tick().await;
        settings.capture_fields.document = true;
        h.shared.set_settings(settings);
        h.advance(2000);
        h.engine.tick().await;
        let rows = query("SELECT document_ref,project_root FROM frame_documents")
            .fetch_all(h.store().pool())
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get::<String, _>(0), "/proof/example.rs");
        assert!(rows[0].get::<Option<String>, _>(1).is_none());
        for url in [
            "https://host/secret",
            "file://host/a",
            "file:///a?auth=s",
            "file:///a#frag",
            "file:////other/a",
        ] {
            assert!(crate::activity::filter::local_document(url).is_none());
        }
    }

    #[tokio::test]
    async fn precision_health_time_reversal_never_recounts_old_time() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        h.advance(2000);
        h.engine.tick().await;
        h.advance(-5000);
        h.engine.tick().await;
        h.advance(2000);
        h.engine.tick().await;
        assert_eq!(h.frames().await.len(), 2);
        assert_eq!(h.status()["reducedQuality"], true);
    }

    #[tokio::test]
    async fn precision_levels_safety_gate_still_applies_after_expiry() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.shared.pause_for_quarter_hour(h.engine.clock.now_utc());
        h.engine.tick().await;
        h.advance(900000);
        h.engine.tick().await;
        assert_eq!(h.frames().await.len(), 1);
        assert!(!h.shared.manual_pause());
        h.shared.set_manual_pause(true);
        h.shared.pause_for_quarter_hour(h.engine.clock.now_utc());
        h.advance(900000);
        h.engine.tick().await;
        assert!(h.shared.manual_pause());
        assert_eq!(h.frames().await.len(), 1);
    }

    #[tokio::test]
    async fn precision_health_tick_is_not_a_write_or_a_cursor() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.platform.focused = None;
        let start = h.engine.clock.now_utc();
        h.engine.tick().await;
        assert_eq!(h.status()["lastTickAt"], timestamp(start));
        assert!(h.status()["lastStoredAt"].is_null());
        h.advance(2000);
        h.engine.platform.focused = Some(zed());
        let stored = h.engine.clock.now_utc();
        h.engine.tick().await;
        assert_eq!(h.status()["lastStoredAt"], timestamp(stored));
        assert!(h.status()["processedThrough"].is_null());
        h.store()
            .advance_processing_cursor("timeline", 1, stored)
            .await
            .unwrap();
        for _ in 0..2 {
            h.advance(2000);
            h.engine.platform.permissions.accessibility = PermissionState::Denied;
            h.engine.tick().await;
        }
        let status = h.status();
        assert_eq!(
            status["lastTickAt"],
            timestamp(start + chrono::Duration::seconds(6))
        );
        assert_eq!(status["lastStoredAt"], timestamp(stored));
        assert_eq!(status["processedThrough"], timestamp(stored));
        use sqlx::row::Row;
        let rows = sqlx::query::query(
            "SELECT reason, start_ms, end_ms FROM capture_intervals ORDER BY id",
        )
        .fetch_all(h.store().pool())
        .await
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].get::<String, _>(0), "permissions");
        assert_eq!(rows[2].get::<i64, _>(1), start.timestamp_millis() + 4000);
        assert_eq!(rows[2].get::<i64, _>(2), start.timestamp_millis() + 6000);
    }

    #[tokio::test]
    async fn precision_health_failed_write_is_visible_and_recovery_never_replays_content() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        let first = h.shared.last_frame_at();
        let db = h.store();
        sqlx::query::query("CREATE TRIGGER deny BEFORE INSERT ON frames BEGIN SELECT RAISE(ABORT,'unavailable'); END").execute(db.pool()).await.unwrap();
        h.advance(2000);
        h.engine.tick().await;
        assert!(matches!(h.shared.state(), CaptureState::Error { .. }));
        assert_eq!(h.shared.last_frame_at(), first);
        sqlx::query::query("DROP TRIGGER deny")
            .execute(db.pool())
            .await
            .unwrap();
        h.advance(2000);
        h.shared.set_settings(enabled_settings());
        h.engine.tick().await;
        assert_eq!(h.shared.state(), CaptureState::Active);
        assert_eq!(h.frames().await.len(), 2);
    }

    #[tokio::test]
    async fn precision_levels_continuity_requires_consent_and_never_copies_content() {
        for (level, continuity, ax, screen, expected) in [
            ("intelligent", true, true, false, Some("contextual")),
            ("intelligent", true, false, true, Some("basic")),
            ("intelligent", false, true, false, None),
            ("basic", false, true, true, Some("basic")),
            ("contextual", false, true, true, Some("contextual")),
            ("intelligent", true, true, true, Some("intelligent")),
        ] {
            let settings = serde_json::from_value(
                serde_json::json!({"captureLevel":level,"allowContinuity":continuity}),
            )
            .unwrap();
            let mut p = FakePlatform::granted();
            if !ax {
                p.permissions.accessibility = PermissionState::Denied;
            }
            if !screen {
                p.permissions.screen_recording = PermissionState::Denied;
            }
            let mut h = Harness::new(p, settings);
            h.engine.tick().await;
            let frames = h.frames().await;
            assert_eq!(
                frames.len(),
                usize::from(expected.is_some()),
                "{level} / {continuity} / {ax} / {screen}"
            );
            assert_eq!(h.status()["effectiveLevel"].as_str(), expected);
            if let Some(frame) = frames.first() {
                assert_eq!(frame.window_title.is_some(), expected != Some("basic"));
                assert_eq!(frame.text.is_some(), expected == Some("intelligent"));
                assert_eq!(
                    lock(&h.calls).accessibility.is_empty(),
                    expected != Some("intelligent")
                );
                if expected == Some("basic") {
                    assert!(h.events().await.is_empty());
                }
            }
        }
    }

    #[tokio::test]
    async fn precision_levels_drop_uncertain_windows_and_recheck_editor_before_commit() {
        for after in [
            None,
            Some(WindowDescriptor {
                private_window: true,
                ..zed()
            }),
            Some(chrome("https://youtube.com")),
        ] {
            let mut p = FakePlatform::granted();
            p.focused_reads = VecDeque::from([Some(zed()), after]);
            let mut h = Harness::new(p, enabled_settings());
            h.engine.tick().await;
            assert!(h.frames().await.is_empty());
            assert!(h.events().await.is_empty());
        }
        let mut p = FakePlatform::granted();
        p.focused = Some(WindowDescriptor {
            browser_url: None,
            ..chrome("")
        });
        let mut h = Harness::new(p, ActivitySettings::default());
        h.engine.tick().await;
        assert!(h.frames().await.is_empty());
        assert!(lock(&h.calls).ocr.is_empty());
        assert!(lock(&h.calls).accessibility.is_empty());
    }

    #[test]
    fn precision_levels_preserve_whole_configuration_and_restore_two_restarts() {
        use crate::activity::settings::{load_at_startup, save};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.json");
        let mut unit = serde_json::to_value(ActivitySettings::default()).unwrap();
        unit["enabled"] = false.into();
        unit["mcpServer"] = false.into();
        unit["notifications"]["future"] = 42.into();
        unit["captureLevel"] = "basic".into();
        unit["allowContinuity"] = true.into();
        unit["unrelated"] = serde_json::json!({"extra":[1,2]});
        let backup = serde_json::to_vec(&unit).unwrap();
        std::fs::write(&path, &backup).unwrap();
        let mut settings = load_at_startup(&path);
        settings.retention_days = 42;
        save(&path, &settings).unwrap();
        unit["retentionDays"] = 42.into();
        for _ in 0..2 {
            let current = load_at_startup(&path);
            assert!(!current.enabled && !current.mcp_server);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap())
                    .unwrap(),
                unit
            );
        }
        std::fs::write(&path, &backup).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), backup);
    }
    #[tokio::test]
    async fn precision_health_stall_is_deduplicated_and_rearms_after_recovery() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        let started = Instant::now();
        assert!(!h
            .shared
            .observe_progress(started + Duration::from_secs(59), true));
        assert!(h
            .shared
            .observe_progress(started + Duration::from_secs(60), true));
        assert!(!h
            .shared
            .observe_progress(started + Duration::from_secs(61), true));
        assert_eq!(h.status()["reason"], "stalled");
        h.advance(62000);
        h.engine.tick().await;
        assert_eq!(h.shared.state(), CaptureState::Active);
        assert_eq!(h.frames().await.len(), 2);
        assert!(h
            .shared
            .observe_progress(Instant::now() + Duration::from_secs(60), true));
        h.shared.set_manual_pause(true);
        h.engine.tick().await;
        assert!(!h
            .shared
            .observe_progress(Instant::now() + Duration::from_secs(75), true));
    }

    #[tokio::test]
    async fn precision_health_migration_is_atomic_and_does_not_backdate_permissions() {
        use sqlx::query::query;
        use sqlx::row::Row;
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.tick().await;
        let db = h.shared.take_store().unwrap();
        for sql in ["DROP TABLE IF EXISTS capture_intervals","DELETE FROM schema_migrations WHERE version>=7","CREATE TRIGGER deny BEFORE INSERT ON schema_migrations BEGIN SELECT RAISE(ABORT,'unavailable'); END"] {
            query(sql).execute(db.pool()).await.unwrap();
        }
        let open = || ActivityStore::open(&h.engine.db_path, h.keys.as_ref());
        assert!(open().await.is_err());
        assert_eq!(
            query("SELECT count(*) FROM sqlite_master WHERE name='capture_intervals'")
                .fetch_one(db.pool())
                .await
                .unwrap()
                .get::<i64, _>(0),
            0
        );
        query("DROP TRIGGER deny").execute(db.pool()).await.unwrap();
        db.close().await;
        h.shared.replace_store(None, StoreStatus::Ready);
        h.advance(7200000);
        h.engine.platform.permissions.screen_recording = PermissionState::Denied;
        h.engine.tick().await;
        assert_eq!(h.frames().await.len(), 1);
        let rows = query("SELECT reason, start_ms FROM capture_intervals ORDER BY id")
            .fetch_all(h.store().pool())
            .await
            .unwrap();
        assert_eq!(rows[0].get::<String, _>(0), "unknown");
        assert_eq!(rows[1].get::<String, _>(0), "permissions");
        assert_eq!(
            rows[1].get::<i64, _>(1),
            h.engine.clock.now_utc().timestamp_millis()
        );
    }

    #[tokio::test]
    async fn precision_levels_revocation_during_extraction_and_timed_pause_fail_closed() {
        let mut h = Harness::new(FakePlatform::granted(), enabled_settings());
        h.engine.platform.revoke_on_read = true;
        h.engine.tick().await;
        assert!(h.frames().await.is_empty());
        assert!(h.events().await.is_empty());
        h.shared.pause_for_quarter_hour(h.engine.clock.now_utc());
        h.advance(899999);
        h.engine.tick().await;
        assert_eq!(h.shared.state().pause_reason(), Some(PauseReason::Manual));
        h.advance(1);
        h.engine.tick().await;
        assert!(!h.shared.manual_pause());
        assert!(matches!(
            h.shared.state(),
            CaptureState::NeedsPermissions { .. }
        ));
        assert!(h.frames().await.is_empty());
    }
}

#[cfg(test)]
mod agent_settings_admission_tests {
    use super::*;
    #[test]
    fn revoked_authority_is_checked_after_the_settings_lock_and_does_not_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let shared = Arc::new(ActivityShared::new(ActivitySettings::default()));
        let guard = shared.settings_update.lock().unwrap();
        let revoked = Arc::new(AtomicBool::new(false));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (checked_tx, checked_rx) = std::sync::mpsc::channel();
        let worker = {
            let shared = shared.clone();
            let revoked = revoked.clone();
            let path = path.clone();
            std::thread::spawn(move || {
                entered_tx.send(()).unwrap();
                shared.update_settings_checked(
                    &path,
                    || {
                        checked_tx.send(()).unwrap();
                        if revoked.load(Ordering::SeqCst) {
                            Err(crate::domain::types::AppError::new(
                                "turn_expired",
                                "revoked",
                            ))
                        } else {
                            Ok(())
                        }
                    },
                    |settings| settings.enabled = false,
                )
            })
        };
        entered_rx.recv().unwrap();
        assert!(checked_rx.try_recv().is_err());
        revoked.store(true, Ordering::SeqCst);
        drop(guard);
        assert_eq!(worker.join().unwrap().unwrap_err().code, "turn_expired");
        assert!(shared.settings().enabled);
        assert!(!path.exists());
    }
}

#[cfg(test)]
mod agent_settings_durable_stop_tests {
    use super::*;
    #[tokio::test]
    async fn durable_stop_blocks_a_waiting_save_even_before_registry_revocation() {
        let broker = crate::approval_broker::testing::TestBroker::new([]).await;
        let binding = broker.turn(crate::llm::cli::CliKind::Claude, true).await;
        let registry = crate::mcp_server::turns::TurnRegistry::default();
        registry.issue(binding.clone());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let shared = Arc::new(ActivityShared::new(ActivitySettings::default()));
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let _guard = shared.settings_update.lock().unwrap();
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        };
        locked_rx.recv().unwrap();
        let pool = broker.pool().clone();
        let run_id = binding.run_id.clone();
        let runtime = tokio::runtime::Handle::current();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let worker = {
            let shared = shared.clone();
            let path = path.clone();
            let binding = binding.clone();
            std::thread::spawn(move || {
                entered_tx.send(()).unwrap();
                shared.update_settings_checked(
                    &path,
                    || {
                        runtime.block_on(crate::mcp_server::tools::revalidate_binding(
                            None, &pool, &binding, "default",
                        ))
                    },
                    |settings| settings.enabled = false,
                )
            })
        };
        entered_rx.recv().unwrap();
        sqlx::query::query("UPDATE agent_runs SET status='cancelled' WHERE id=?")
            .bind(run_id)
            .execute(broker.pool())
            .await
            .unwrap();
        assert!(registry.contains_binding(&binding));
        release_tx.send(()).unwrap();
        let result = tokio::task::spawn_blocking(move || {
            holder.join().unwrap();
            worker.join().unwrap()
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().code, "turn_expired");
        assert!(shared.settings().enabled);
        assert!(!path.exists());
    }
}
