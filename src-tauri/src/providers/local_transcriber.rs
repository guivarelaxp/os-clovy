//! Offline JSON-lines client for the pinned Swift helper.
use super::groq::{TimedTranscription, TranscriptSegment, TranscriptionProviderResult};
use super::transcription::{LocalModelId, LocalSelection};
use crate::domain::types::AppError;
use serde::Deserialize;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::{watch, Mutex},
};
pub const LOCAL_TRANSCRIBER_FAILED_MESSAGE: &str =
    "The local transcription model failed. Try again or reinstall it in Settings > Models.";
fn failed() -> AppError {
    AppError::new("local_transcriber_failed", LOCAL_TRANSCRIBER_FAILED_MESSAGE)
}
#[derive(Clone, Debug, Deserialize)]
pub struct Token {
    pub t: String,
    pub start_ms: i64,
    pub end_ms: i64,
}
#[derive(Clone, Debug, Deserialize)]
pub struct LocalTranscription {
    pub text: String,
    pub tokens: Vec<Token>,
    pub duration_ms: i64,
    pub language: Option<String>,
}
impl LocalTranscription {
    pub fn plain(self) -> Result<TranscriptionProviderResult, AppError> {
        if self.text.trim().is_empty() {
            return Err(AppError::new("no_speech", "No speech detected."));
        }
        Ok(TranscriptionProviderResult {
            text: self.text,
            language: self.language,
            provider: "local".into(),
        })
    }
    pub fn timed(self) -> Result<TimedTranscription, AppError> {
        self.clone().plain()?;
        let mut segments: Vec<TranscriptSegment> = Vec::new();
        for token in self.tokens {
            if token.start_ms < 0
                || token.end_ms < token.start_ms
                || token.end_ms > self.duration_ms
            {
                return Err(failed());
            }
            if segments
                .last()
                .is_some_and(|previous| token.start_ms < previous.start_ms)
            {
                return Err(failed());
            }
            let text = token.t.replace('▁', " ");
            if let Some(previous) = segments
                .last_mut()
                .filter(|previous| token.start_ms - previous.end_ms < 400)
            {
                previous.text.push_str(&text);
                previous.end_ms = previous.end_ms.max(token.end_ms);
            } else {
                segments.push(TranscriptSegment {
                    start_ms: token.start_ms,
                    end_ms: token.end_ms,
                    text,
                });
            }
        }
        for segment in &mut segments {
            segment.text = segment.text.trim().to_string();
        }
        segments.retain(|segment| !segment.text.is_empty());
        if segments.is_empty() {
            return Err(failed());
        }
        Ok(TimedTranscription {
            language: self.language,
            segments,
        })
    }
}
pub trait LocalTranscribe: Send + Sync {
    fn transcribe<'a>(
        &'a self,
        model: &'a LocalSelection,
        audio_path: &'a Path,
        language: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<LocalTranscription, AppError>> + Send + 'a>>;
}

struct Process {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    model_id: LocalModelId,
    model_dir: PathBuf,
    request_id: u64,
    last_activity: tokio::time::Instant,
}
impl Process {
    async fn request(
        &mut self,
        mut value: serde_json::Value,
    ) -> Result<serde_json::Value, AppError> {
        self.request_id += 1;
        value["request_id"] = self.request_id.into();
        value["model_id"] = self.model_id.as_str().into();
        let mut bytes = serde_json::to_vec(&value).map_err(|_| failed())?;
        bytes.push(b'\n');
        self.input.write_all(&bytes).await.map_err(|_| failed())?;
        self.input.flush().await.map_err(|_| failed())?;
        let mut response = Vec::new();
        loop {
            let buffer = self.output.fill_buf().await.map_err(|_| failed())?;
            if buffer.is_empty() {
                return Err(failed());
            }
            let length = buffer
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|i| i + 1)
                .unwrap_or(buffer.len());
            if response.len() + length > 8 * 1024 * 1024 {
                return Err(failed());
            }
            let complete = buffer[length - 1] == b'\n';
            response.extend_from_slice(&buffer[..length]);
            self.output.consume(length);
            if complete {
                break;
            }
        }
        let value: serde_json::Value = serde_json::from_slice(&response).map_err(|_| failed())?;
        if value["ok"] != true
            || value["request_id"] != self.request_id
            || value["model_id"] != self.model_id.as_str()
        {
            return Err(failed());
        }
        Ok(value)
    }
    async fn stop(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}
fn idle_timeout(debug: bool, seconds: Option<&str>) -> Duration {
    let value = seconds
        .filter(|_| debug)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (1..3600).contains(n))
        .unwrap_or(3600);
    Duration::from_secs(value)
}

pub struct LocalTranscriber {
    idle: Duration,
    executable: PathBuf,
    timeout: Duration,
    process: Mutex<Option<Process>>,
    stop: watch::Sender<bool>,
    selected: std::sync::Mutex<Option<LocalModelId>>,
}

impl LocalTranscriber {
    fn new(executable: PathBuf, timeout: Duration, idle: Duration) -> Self {
        Self {
            idle,
            executable,
            timeout,
            process: Mutex::new(None),
            stop: watch::channel(false).0,
            selected: std::sync::Mutex::new(None),
        }
    }

    fn selected(&self) -> Option<LocalModelId> {
        *self
            .selected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn select(&self, model: Option<LocalModelId>) {
        *self
            .selected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = model;
    }

    async fn call(
        &self,
        model: &LocalSelection,
        request: Option<serde_json::Value>,
        reason: &str,
    ) -> Result<serde_json::Value, AppError> {
        let mut stopped = self.stop.subscribe();
        let mut slot = self.process.lock().await;
        if *stopped.borrow() {
            return Err(failed());
        }
        if request.is_none() && self.selected() != Some(model.id) {
            return Ok(serde_json::json!({"ok": true}));
        }

        // Own the process while awaiting: cancellation/drop cannot leave an
        // unread response in the pipe. A selection change never interrupts it.
        let mut process = slot.take();
        let operation = async {
            if process
                .as_ref()
                .is_some_and(|p| p.model_id != model.id || p.model_dir != model.directory)
            {
                if let Some(old) = process.take() {
                    old.stop().await;
                }
            }
            if process.is_none() {
                let mut child = crate::hide_console::tokio_command(&self.executable)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|_| failed())?;
                let input = child.stdin.take().ok_or_else(failed)?;
                let output = BufReader::new(child.stdout.take().ok_or_else(failed)?);
                process = Some(Process {
                    child,
                    input,
                    output,
                    model_id: model.id,
                    model_dir: model.directory.clone(),
                    request_id: 0,
                    last_activity: tokio::time::Instant::now(),
                });
                let response = process
                    .as_mut()
                    .ok_or_else(failed)?
                    .request(serde_json::json!({"op":"load","model_dir":model.directory}))
                    .await?;
                eprintln!(
                    "Local transcriber loaded model={} reason={reason} load_ms={}",
                    model.id.as_str(),
                    response["load_ms"].as_f64().unwrap_or_default()
                );
            }
            match request {
                Some(request) => process.as_mut().ok_or_else(failed)?.request(request).await,
                None => Ok(serde_json::json!({"ok":true})),
            }
        };
        let result = tokio::select! {
            result = tokio::time::timeout(self.timeout, operation) => result.unwrap_or_else(|_| Err(failed())),
            _ = stopped.changed() => Err(failed()),
        };
        if result.is_ok() && self.selected() == Some(model.id) {
            if let Some(process) = process.as_mut() {
                process.last_activity = tokio::time::Instant::now();
            }
            *slot = process;
        } else if let Some(process) = process {
            process.stop().await;
        }
        result
    }

    async fn reap_idle(self: Arc<Self>, active: impl Fn() -> bool) {
        let mut stopped = self.stop.subscribe();
        let mut delay = self.idle;
        let mut tracking_capture = false;
        while !*stopped.borrow() {
            tokio::select! {
                _ = stopped.changed() => break,
                _ = tokio::time::sleep(delay) => {}
            }
            let mut slot = self.process.lock().await;
            delay = self.idle;
            let Some(process) = slot.as_mut() else {
                tracking_capture = false;
                continue;
            };
            let capturing = active();
            // Start a full idle window when capture ends. Finalizing the audio
            // and queuing transcription can take longer than a capture poll.
            if capturing || tracking_capture {
                process.last_activity = tokio::time::Instant::now();
                tracking_capture = capturing;
                if capturing {
                    delay = self.idle.min(Duration::from_millis(500));
                }
            } else if let Some(left) = self.idle.checked_sub(process.last_activity.elapsed()) {
                delay = left;
            } else if let Some(process) = slot.take() {
                let id = process.model_id;
                process.stop().await;
                eprintln!(
                    "Local transcriber released model={} reason=idle",
                    id.as_str()
                );
            }
        }
    }

    async fn ensure_warm(&self, model: &LocalSelection) -> Result<(), AppError> {
        // A warm call also renews a resident model without sending another load.
        self.call(model, None, "capture").await.map(|_| ())
    }

    #[cfg(all(test, unix))]
    async fn warm(&self, model: &LocalSelection) -> Result<(), AppError> {
        self.call(model, None, "selection").await.map(|_| ())
    }

    async fn shutdown(&self) {
        self.stop.send_replace(true);
        if let Some(process) = self.process.lock().await.take() {
            process.stop().await;
        }
    }

    async fn retire_unselected(&self) {
        let mut slot = self.process.lock().await;
        if slot
            .as_ref()
            .is_some_and(|process| self.selected() != Some(process.model_id))
        {
            if let Some(process) = slot.take() {
                process.stop().await;
            }
        }
    }

    #[cfg(target_os = "macos")]
    async fn unload(&self, id: LocalModelId, dir: &Path) {
        let mut slot = self.process.lock().await;
        if slot
            .as_ref()
            .is_some_and(|process| process.model_id == id && process.model_dir.starts_with(dir))
        {
            if let Some(process) = slot.take() {
                process.stop().await;
            }
        }
    }
}
impl LocalTranscribe for LocalTranscriber {
    fn transcribe<'a>(
        &'a self,
        model: &'a LocalSelection,
        audio_path: &'a Path,
        language: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<LocalTranscription, AppError>> + Send + 'a>> {
        Box::pin(async move {
            let result = self.call(model, Some(serde_json::json!({"op":"transcribe","audio_path":audio_path,"language":language})),"demand").await?;
            serde_json::from_value(result).map_err(|_| failed())
        })
    }
}
static CLIENT: OnceLock<Arc<LocalTranscriber>> = OnceLock::new();
pub fn setup(app: &mut tauri::App) {
    use tauri::Manager;
    if !super::local_transcription_supported() {
        return;
    }
    let relative = "Clovy Local Transcriber.app/Contents/MacOS/clovy-local-transcriber";
    let packaged = app
        .path()
        .resource_dir()
        .ok()
        .map(|path| path.join("native/bin").join(relative));
    let development = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|root| root.join(".tauri-helper").join(relative));
    let executable = if cfg!(debug_assertions) {
        development.filter(|path| path.is_file()).or(packaged)
    } else {
        packaged
    };
    if let Some(executable) = executable {
        let client = CLIENT.get_or_init(|| {
            let idle = idle_timeout(
                cfg!(debug_assertions),
                std::env::var("CLOVY_LOCAL_MODEL_IDLE_SECS").ok().as_deref(),
            );
            let client = Arc::new(LocalTranscriber::new(
                executable,
                Duration::from_secs(120),
                idle,
            ));
            tauri::async_runtime::spawn(client.clone().reap_idle(|| {
                crate::update_gate::UPDATE_GATE.capture_active(crate::updates::capture_active)
            }));
            client
        });
        app.manage(client.clone());
        refresh_selection("startup");
    }
}
pub async fn transcribe(
    model: &LocalSelection,
    audio_path: &Path,
    language: Option<&str>,
) -> Result<LocalTranscription, AppError> {
    let result = async {
        #[cfg(test)]
        if let Ok(fake) = TEST_LOCAL.try_with(Arc::clone) {
            return fake.transcribe(model, audio_path, language).await;
        }
        CLIENT
            .get()
            .ok_or_else(failed)?
            .transcribe(model, audio_path, language)
            .await
    }
    .await;
    result.map_err(|mut error| {
        error.message = format!(
            "{} failed to transcribe. Try again or reinstall it in Settings > Models.",
            model.id.name()
        );
        error.details = Some(serde_json::json!({ "model": model.id.name() }));
        error
    })
}

pub fn ensure_warm() {
    if let Some(client) = CLIENT.get() {
        if let Some(id) = client.selected() {
            let client = client.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(model) = super::transcription::acquire_local(id) {
                    let _ = client.ensure_warm(&model).await;
                }
            });
        }
    }
}

pub fn selection_changed() {
    refresh_selection("selection");
}

fn refresh_selection(reason: &'static str) {
    if let Some(client) = CLIENT.get() {
        let selected = {
            let mut slot = client
                .selected
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let settings = super::effective_current_settings();
            *slot = (settings.transcription_provider == super::PROVIDER_LOCAL)
                .then(|| LocalModelId::parse(&settings.transcription_model))
                .flatten();
            *slot
        };
        let client = client.clone();
        tauri::async_runtime::spawn(async move {
            client.retire_unselected().await;
            if let Some(model) =
                selected.and_then(|id| super::transcription::acquire_local(id).ok())
            {
                let _ = client.call(&model, None, reason).await;
            }
        });
    }
}

#[cfg(target_os = "macos")]
pub async fn unload(id: LocalModelId, dir: &Path) {
    if let Some(client) = CLIENT.get() {
        client.unload(id, dir).await;
    }
}

pub async fn shutdown() {
    if let Some(client) = CLIENT.get() {
        client.select(None);
        client.shutdown().await;
    }
}
#[cfg(test)]
tokio::task_local! { pub(crate) static TEST_LOCAL: Arc<dyn LocalTranscribe>; }

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn fake(body: &str, timeout: Duration) -> (tempfile::TempDir, LocalTranscriber) {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("helper");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ncd '{}'\n{}\n", dir.path().display(), body),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let helper = LocalTranscriber::new(script, timeout, Duration::from_secs(3600));
        helper.select(Some(LocalModelId::ParakeetUltra));
        (dir, helper)
    }
    const GOOD: &str = r#"echo $$ >> pids
while IFS= read -r line; do
 echo "$line" >> requests
 request_id=${line#*'"request_id":'}
 request_id=${request_id%%[!0-9]*}
 model_id=${line#*'"model_id":"'}
 model_id=${model_id%%\"*}
 case "$line" in
 *'"op":"load"'*) printf '{"ok":true,"request_id":%s,"model_id":"%s"}\n' "$request_id" "$model_id";;
 *) printf '{"ok":true,"request_id":%s,"model_id":"%s","text":"Olá mundo","tokens":[{"t":"▁Olá","start_ms":0,"end_ms":100},{"t":"▁mundo","start_ms":500,"end_ms":700}],"duration_ms":700,"language":"pt"}\n' "$request_id" "$model_id";;
 esac
done"#;
    #[test]
    fn release_ignores_debug_deadline() {
        assert_eq!(idle_timeout(false, Some("5")), Duration::from_secs(3600));
        assert_eq!(idle_timeout(true, Some("0")), Duration::from_secs(3600));
        assert_eq!(idle_timeout(true, Some("5")), Duration::from_secs(5));
    }

    async fn wait_idle(client: &LocalTranscriber) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while client.process.lock().await.is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn idle_reaps_then_loads_again_only_when_needed() {
        let (dir, mut client) = fake(GOOD, Duration::from_secs(3));
        client.idle = Duration::from_millis(100);
        let model = LocalSelection::fixture("/model", LocalModelId::ParakeetUltra);
        let client = Arc::new(client);
        let task = tokio::spawn(client.clone().reap_idle(|| false));
        client.select(None);
        client.ensure_warm(&model).await.unwrap();
        assert!(!dir.path().join("pids").exists());
        client.select(Some(model.id));
        for _ in 0..2 {
            client
                .transcribe(&model, Path::new("test.wav"), None)
                .await
                .unwrap();
        }
        wait_idle(&client).await;
        client
            .transcribe(&model, Path::new("test.wav"), None)
            .await
            .unwrap();
        wait_idle(&client).await;
        client.ensure_warm(&model).await.unwrap();
        client.ensure_warm(&model).await.unwrap();
        client.shutdown().await;
        task.await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pids"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        let ops: Vec<_> = std::fs::read_to_string(dir.path().join("requests"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["op"].clone())
            .collect();
        assert_eq!(
            ops,
            [
                "load",
                "transcribe",
                "transcribe",
                "load",
                "transcribe",
                "load"
            ]
        );
    }

    #[tokio::test]
    async fn long_capture_keeps_the_same_process_until_delayed_transcription() {
        let (dir, mut client) = fake(GOOD, Duration::from_secs(3));
        client.idle = Duration::from_secs(2);
        let client = Arc::new(client);
        let model = LocalSelection::fixture("/model", LocalModelId::ParakeetUltra);
        let gate = Arc::new(crate::update_gate::UpdateGate::new());
        let recording = gate.begin_recording_start().unwrap();
        client.ensure_warm(&model).await.unwrap();

        let checked = Arc::new(tokio::sync::Notify::new());
        let observed = checked.clone();
        let held = gate.clone();
        let task = tokio::spawn(client.clone().reap_idle(move || {
            let active = held.capture_active(|| false);
            if active {
                observed.notify_one();
            }
            active
        }));
        tokio::time::timeout(Duration::from_secs(5), checked.notified())
            .await
            .expect("the idle deadline must pass during recording");
        drop(recording);
        // Finalizing and queuing the audio can take longer than one capture poll.
        tokio::time::sleep(Duration::from_millis(800)).await;
        client
            .transcribe(&model, Path::new("take.wav"), Some("pt"))
            .await
            .unwrap();
        client.shutdown().await;
        task.await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pids"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn capture_start_renews_a_resident_process_without_another_load() {
        let (dir, client) = fake(GOOD, Duration::from_secs(3));
        let model = LocalSelection::fixture("/model", LocalModelId::ParakeetUltra);
        client.warm(&model).await.unwrap();
        let before = client.process.lock().await.as_ref().unwrap().last_activity;
        tokio::time::sleep(Duration::from_millis(10)).await;
        client.ensure_warm(&model).await.unwrap();
        let after = client.process.lock().await.as_ref().unwrap().last_activity;
        client.shutdown().await;
        assert!(after > before);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("requests"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn idle_waits_for_capture_and_an_inflight_request() {
        let slow = GOOD.replace("*) printf", "*) sleep 0.25; printf");
        let (dir, mut client) = fake(&slow, Duration::from_secs(4));
        client.idle = Duration::from_millis(80);
        let client = Arc::new(client);
        let gate = Arc::new(crate::update_gate::UpdateGate::new());
        gate.begin_dictation_take("active").unwrap();
        let held = gate.clone();
        let task = tokio::spawn(
            client
                .clone()
                .reap_idle(move || held.capture_active(|| false)),
        );
        let model = LocalSelection::fixture("/model", LocalModelId::ParakeetUltra);
        client.ensure_warm(&model).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(client.process.lock().await.is_some());
        gate.end_dictation_take("active");
        client
            .transcribe(&model, Path::new("test.wav"), None)
            .await
            .unwrap();
        assert!(client.process.lock().await.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pids"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        wait_idle(&client).await;
        client.shutdown().await;
        task.await.unwrap();
    }
    #[tokio::test]
    async fn parakeet_review_disable_reaps_a_process_returned_by_an_overlapping_call() {
        let (_dir, helper) = fake(GOOD, Duration::from_secs(2));
        helper
            .warm(&LocalSelection::fixture(
                "/model",
                LocalModelId::ParakeetUltra,
            ))
            .await
            .unwrap();
        // A successful call owns the slot until it has restored its process.
        let mut slot = helper.process.lock().await;
        let process = slot.take();
        helper.select(None);
        *slot = process;
        drop(slot);
        helper.retire_unselected().await;
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if helper.process.lock().await.is_none() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("Deselecting Local must clear a helper restored by an overlapping call");
    }

    #[tokio::test]
    async fn helper_reuses_load_serializes_and_shutdown_reaps() {
        let (dir, helper) = fake(GOOD, Duration::from_secs(2));
        helper
            .warm(&LocalSelection::fixture(
                "/model",
                LocalModelId::ParakeetUltra,
            ))
            .await
            .unwrap();
        let model = LocalSelection::fixture("/model", LocalModelId::ParakeetUltra);
        let (a, b) = tokio::join!(
            helper.transcribe(&model, Path::new("/take.m4a"), Some("pt")),
            helper.transcribe(&model, Path::new("/take.wav"), None)
        );
        assert_eq!(a.unwrap().plain().unwrap().text, "Olá mundo");
        assert_eq!(b.unwrap().timed().unwrap().segments.len(), 2);
        helper.shutdown().await;
        let requests = std::fs::read_to_string(dir.path().join("requests")).unwrap();
        assert_eq!(requests.lines().count(), 3);
        assert_eq!(requests.matches("\"op\":\"load\"").count(), 1);
        let pid: i32 = std::fs::read_to_string(dir.path().join("pids"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert!(helper
            .transcribe(&model, Path::new("/late.wav"), None)
            .await
            .is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pids"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    #[tokio::test]
    async fn helper_reuses_each_local_model_and_reloads_on_switch() {
        let (dir, helper) = fake(GOOD, Duration::from_secs(2));
        let ids = LocalModelId::ALL;
        for id in ids {
            helper.select(Some(id));
            let model = LocalSelection::fixture(dir.path().join(id.as_str()), id);
            helper.warm(&model).await.unwrap();
            for language in [None, Some("pt-BR")] {
                helper
                    .transcribe(&model, Path::new("/take.wav"), language)
                    .await
                    .unwrap();
            }
        }
        helper.shutdown().await;
        let requests = std::fs::read_to_string(dir.path().join("requests")).unwrap();
        let messages: Vec<serde_json::Value> = requests
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(messages.len(), 3 * ids.len());
        for (group, id) in messages.chunks_exact(3).zip(ids) {
            assert!(group
                .iter()
                .all(|request| request["model_id"] == id.as_str()));
            assert_eq!(group[0]["op"], "load");
            assert_eq!(
                group[0]["model_dir"],
                serde_json::json!(dir.path().join(id.as_str()))
            );
            assert!(group[1]["language"].is_null());
            assert_eq!(group[2]["language"], "pt-BR");
        }
    }

    #[tokio::test]
    async fn helper_stall_exit_and_invalid_protocol_are_local_failures() {
        for body in [
            "exec sleep 30",
            "exit 7",
            "read line; echo nonsense",
            "read line; echo '{\"ok\":false,\"error\":\"broken\"}'",
        ] {
            let (_dir, helper) = fake(body, Duration::from_millis(60));
            let error = helper
                .warm(&LocalSelection::fixture(
                    "/model",
                    LocalModelId::ParakeetUltra,
                ))
                .await
                .unwrap_err();
            assert_eq!(error.code, "local_transcriber_failed");
            assert_eq!(error.message, LOCAL_TRANSCRIBER_FAILED_MESSAGE);
            helper.shutdown().await;
        }
    }
    #[test]
    fn token_segments_preserve_words_and_split_at_400_ms() {
        let local: LocalTranscription = serde_json::from_value(serde_json::json!({"text":"Olá mundo. Próximo", "tokens":[{"t":"▁Olá","start_ms":0,"end_ms":100},{"t":"▁mun","start_ms":120,"end_ms":200},{"t":"do.","start_ms":200,"end_ms":300},{"t":"▁Próximo","start_ms":700,"end_ms":900}], "duration_ms":900})).unwrap();
        let result = local.timed().unwrap();
        assert_eq!(
            result.segments,
            vec![
                TranscriptSegment {
                    start_ms: 0,
                    end_ms: 300,
                    text: "Olá mundo.".into()
                },
                TranscriptSegment {
                    start_ms: 700,
                    end_ms: 900,
                    text: "Próximo".into()
                }
            ]
        );
    }
    #[test]
    fn empty_transcription_and_invalid_times_fail() {
        let local = LocalTranscription {
            text: " ".into(),
            tokens: vec![],
            duration_ms: 0,
            language: None,
        };
        assert_eq!(local.clone().plain().unwrap_err().code, "no_speech");
        assert_eq!(local.timed().unwrap_err().code, "no_speech");
        let invalid = LocalTranscription {
            text: "word".into(),
            tokens: vec![Token {
                t: "word".into(),
                start_ms: 3,
                end_ms: 1,
            }],
            duration_ms: 4,
            language: None,
        };
        assert_eq!(
            invalid.timed().unwrap_err().code,
            "local_transcriber_failed"
        );
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeLocalTranscriber {
    pub calls: std::sync::Mutex<Vec<(PathBuf, Option<String>)>>,
    pub fail: bool,
    pub expected_model: Option<LocalModelId>,
}
#[cfg(test)]
impl LocalTranscribe for FakeLocalTranscriber {
    fn transcribe<'a>(
        &'a self,
        model: &'a LocalSelection,
        audio_path: &'a Path,
        language: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<LocalTranscription, AppError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(expected) = self.expected_model {
                assert_eq!(model.id, expected);
            }
            self.calls
                .lock()
                .unwrap()
                .push((audio_path.into(), language.map(str::to_string)));
            if self.fail {
                return Err(failed());
            }
            Ok(LocalTranscription {
                text: "Olá mundo".into(),
                tokens: (0..3)
                    .map(|i| Token {
                        t: format!("▁Turno {i}"),
                        start_ms: i * 1000,
                        end_ms: i * 1000 + 300,
                    })
                    .collect(),
                duration_ms: 2300,
                language: language.map(str::to_string),
            })
        })
    }
}

#[cfg(test)]
pub(crate) struct NetworkSentinel {
    pub origin: String,
    pub requests: Arc<std::sync::atomic::AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
#[cfg(test)]
impl NetworkSentinel {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = requests.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(b"HTTP/1.1 500 Unexpected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            }
        });
        Self {
            origin,
            requests,
            task,
        }
    }
    pub fn assert_unused(&self) {
        assert_eq!(
            self.requests.load(Ordering::SeqCst),
            0,
            "Local reached the network sentinel"
        );
    }
}
#[cfg(test)]
impl Drop for NetworkSentinel {
    fn drop(&mut self) {
        self.task.abort();
    }
}
