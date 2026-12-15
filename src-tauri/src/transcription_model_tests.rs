use super::*;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[tokio::test]
async fn transcription_model_stale_install_status_can_be_repaired() {
    let directory = tempfile::tempdir().unwrap();
    let http = server(false, false).await;
    let model = TranscriptionModel::new(directory.path().join("managed"), manifest());
    model.install(&http.url, |_| {}).await.unwrap();
    std::fs::remove_file(model.directory().join("installed.json")).unwrap();
    assert_eq!(model.state(), ModelState::Absent);
    model.install(&http.url, |_| {}).await.unwrap();
    assert!(matches!(model.state(), ModelState::Ready { .. }));
    assert_eq!(http.seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn transcription_model_concurrent_install_requests_join_the_same_download() {
    let directory = tempfile::tempdir().unwrap();
    let http = server(false, true).await;
    let model = TranscriptionModel::new(directory.path().join("managed"), manifest());
    let (primary, joined) = tokio::join!(
        model.install(&http.url, |_| {}),
        model.install(&http.url, |_| {}),
    );
    assert!(primary.is_ok());
    assert_eq!(joined, primary);
    assert_eq!(http.seen.lock().unwrap().len(), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn failed_removal_keeps_an_intact_model_ready_and_protects_external_files() {
    let directory = tempfile::tempdir().unwrap();
    let http = server(false, false).await;
    let model = Arc::new(TranscriptionModel::new(
        directory.path().join("managed"),
        manifest(),
    ));
    model.install(&http.url, |_| {}).await.unwrap();
    let external = directory.path().join("external");
    std::fs::write(&external, b"keep this").unwrap();
    std::os::unix::fs::symlink(
        &external,
        model.directory().join("parakeet_vocab.json.part"),
    )
    .unwrap();

    assert!(model.remove().await.is_err());
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    assert!(model.acquire().is_some());
    assert_eq!(std::fs::read(&external).unwrap(), b"keep this");
}

#[tokio::test]
async fn failed_removal_reports_remaining_weights_without_making_them_available() {
    let directory = tempfile::tempdir().unwrap();
    let http = server(false, false).await;
    let model = Arc::new(TranscriptionModel::new(
        directory.path().join("managed"),
        manifest(),
    ));
    model.install(&http.url, |_| {}).await.unwrap();
    // Removal deletes the receipt and the first weight before reaching this
    // directory at the first partial-file path. The vocabulary must survive.
    std::fs::create_dir(model.directory().join("Encoder.mlmodelc/model.mil.part")).unwrap();

    assert!(model.remove().await.is_err());
    assert_eq!(model.state(), ModelState::Absent);
    assert!(!model.directory().join("installed.json").exists());
    assert!(!model
        .directory()
        .join("Encoder.mlmodelc/model.mil")
        .exists());
    assert_eq!(model.installed_bytes(), b"vocabulary".len() as u64);
    assert!(model.acquire().is_none());
}

fn manifest() -> Manifest {
    let files = [
        ("Encoder.mlmodelc/model.mil", b"encoder".as_slice()),
        ("parakeet_vocab.json", b"vocabulary".as_slice()),
    ]
    .into_iter()
    .map(|(path, data)| ModelFile {
        path: path.into(),
        bytes: data.len() as u64,
        sha256: format!("{:x}", Sha256::digest(data)),
        source: None,
    })
    .collect();
    Manifest {
        repository: "fixture/model".into(),
        revision: "fixture".into(),
        total_bytes: 17,
        files,
    }
}
struct Server {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn server(corrupt: bool, delay: bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            while !data.ends_with(b"\r\n\r\n") {
                let mut b = [0; 1];
                if stream.read(&mut b).await.unwrap() == 0 {
                    break;
                }
                data.extend_from_slice(&b);
            }
            let request = String::from_utf8(data).unwrap();
            requests.lock().unwrap().push(request.clone());
            let body: &[u8] = if request.contains("model.mil") {
                b"encoder"
            } else if corrupt {
                b"corruption"
            } else {
                b"vocabulary"
            };
            let start = request
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("range: bytes=")
                        .map(|v| v.trim_end_matches('-').parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            let headers = if start > 0 {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\n",
                    body.len() - 1,
                    body.len()
                )
            } else {
                "HTTP/1.1 200 OK\r\n".into()
            };
            if stream
                .write_all(
                    format!(
                        "{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len() - start
                    )
                    .as_bytes(),
                )
                .await
                .is_err()
            {
                continue;
            }
            for byte in &body[start..] {
                if delay {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
                if stream.write_all(&[*byte]).await.is_err() {
                    break;
                }
            }
        }
    });
    Server { url, seen, task }
}
#[tokio::test]
async fn install_verifies_bytes_and_reopens_ready_without_network() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, false).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    let progress = Mutex::new(Vec::new());
    model
        .install(&server.url, |s| progress.lock().unwrap().push(s))
        .await
        .unwrap();
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    assert!(progress.lock().unwrap().iter().any(|s| matches!(
        s,
        ModelState::Downloading {
            received: 17,
            total: 17
        }
    )));
    let reopened = TranscriptionModel::new(model.dir.clone(), manifest());
    reopened.refresh_from_disk(|_| {}, || {}).await;
    assert_eq!(reopened.state(), ModelState::Ready { bytes: 17 });
    reopened.install(&server.url, |_| {}).await.unwrap();
    assert_eq!(server.seen.lock().unwrap().len(), 2);
    reopened.remove().await.unwrap();
    assert_eq!(reopened.state(), ModelState::Absent);
    assert!(!model.dir.exists());
}
#[tokio::test]
async fn corrupt_file_preserves_verified_files_and_retry_fetches_only_missing() {
    let temp = tempfile::tempdir().unwrap();
    let bad = server(true, false).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    let error = model.install(&bad.url, |_| {}).await.unwrap_err();
    assert!(error.contains("parakeet_vocab.json"));
    assert!(matches!(model.state(), ModelState::Failed { .. }));
    assert_eq!(
        std::fs::read(model.dir.join("Encoder.mlmodelc/model.mil")).unwrap(),
        b"encoder"
    );
    let good = server(false, false).await;
    model.install(&good.url, |_| {}).await.unwrap();
    assert_eq!(good.seen.lock().unwrap().len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn install_refuses_a_partial_link_without_writing_outside_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, false).await;
    let dir = temp.path().join("model");
    let outside = temp.path().join("personal-file");
    std::fs::create_dir_all(dir.join("Encoder.mlmodelc")).unwrap();
    std::fs::write(&outside, b"original").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("Encoder.mlmodelc/model.mil.part")).unwrap();

    let model = TranscriptionModel::new(dir, manifest());
    let result = model.install(&server.url, |_| {}).await;

    assert_eq!(std::fs::read(outside).unwrap(), b"original");
    assert!(result.is_err());
    assert!(server.seen.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn disk_refresh_does_not_accept_weights_in_a_linked_component() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("model");
    let outside = temp.path().join("outside");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("model.mil"), b"encoder").unwrap();
    std::fs::write(dir.join("parakeet_vocab.json"), b"vocabulary").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("Encoder.mlmodelc")).unwrap();

    assert_eq!(reopened_state(dir).await, ModelState::Absent);
}

#[tokio::test]
async fn five_model_directories_install_independently_and_keep_other_files_on_removal() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, false).await;
    let models: Vec<_> = LocalModelId::ALL
        .into_iter()
        .map(|id| {
            let (directory, pinned) = pinned_model(id);
            assert!(pinned.total_bytes > 0);
            Arc::new(TranscriptionModel::new(
                temp.path().join(directory),
                manifest(),
            ))
        })
        .collect();
    for model in &models {
        model.install(&server.url, |_| {}).await.unwrap();
    }
    assert_eq!(models.len(), 5);
    assert_eq!(server.seen.lock().unwrap().len(), 10);
    let active = models[0].acquire().unwrap();
    let error = models[0]
        .begin_removal()
        .err()
        .expect("in-use model is protected");
    assert_eq!(error.code, "local_model_in_use");
    let unrelated = models[1].dir.join("my-file.txt");
    std::fs::write(&unrelated, b"owner").unwrap();
    models[1].remove().await.unwrap();
    assert_eq!(std::fs::read(&unrelated).unwrap(), b"owner");
    assert_eq!(models[1].state(), ModelState::Absent);
    assert_eq!(models[0].state(), ModelState::Ready { bytes: 17 });
    for model in &models[2..] {
        assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    }
    drop(active);
    models[0].remove().await.unwrap();
    assert!(!models[0].dir.exists());
}
#[tokio::test]
async fn cancel_returns_absent_and_resume_uses_range() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, true).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    let watermark = Mutex::new(0);
    model
        .install(&server.url, |s| {
            if let ModelState::Downloading { received, .. } = s {
                if received >= 3 {
                    *lock(&watermark) = received;
                    model.cancel();
                }
            }
        })
        .await
        .unwrap();
    assert_eq!(model.state(), ModelState::Absent);
    assert!(!model.dir.join("installed.json").exists());
    let reopened = TranscriptionModel::new(model.dir.clone(), manifest());
    reopened.refresh_from_disk(|_| {}, || {}).await;
    assert_eq!(reopened.state(), ModelState::Absent);
    reopened.install(&server.url, |_| {}).await.unwrap();
    assert_eq!(reopened.state(), ModelState::Ready { bytes: 17 });
    assert!(server.seen.lock().unwrap().iter().any(|s| s
        .to_ascii_lowercase()
        .contains(&format!("range: bytes={}-", *lock(&watermark)))));
}
#[tokio::test]
async fn parakeet_review_complete_partial_is_verified_before_retry_downloads() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, true).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    model
        .install(&server.url, |state| {
            if matches!(state, ModelState::Downloading { received: 7, .. }) {
                model.cancel();
            }
        })
        .await
        .unwrap();
    assert_eq!(model.state(), ModelState::Absent);
    assert_eq!(
        std::fs::read(model.dir.join("Encoder.mlmodelc/model.mil.part")).unwrap(),
        b"encoder"
    );
    model.install(&server.url, |_| {}).await.unwrap();
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    assert_eq!(
        server
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.contains("model.mil"))
            .count(),
        1
    );
}

#[tokio::test]
async fn parakeet_review_corrupt_complete_partial_is_downloaded_again() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, false).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    std::fs::create_dir_all(model.dir.join("Encoder.mlmodelc")).unwrap();
    std::fs::write(
        model.dir.join("Encoder.mlmodelc/model.mil.part"),
        b"invalid",
    )
    .unwrap();
    model.install(&server.url, |_| {}).await.unwrap();
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    assert_eq!(
        std::fs::read(model.dir.join("Encoder.mlmodelc/model.mil")).unwrap(),
        b"encoder"
    );
    let requests = server.seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .all(|r| !r.to_ascii_lowercase().contains("range:")));
}

#[tokio::test]
async fn disk_without_marker_is_verified_and_size_changes_invalidate_marker() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("model");
    std::fs::create_dir_all(dir.join("Encoder.mlmodelc")).unwrap();
    std::fs::write(dir.join("Encoder.mlmodelc/model.mil"), b"encoder").unwrap();
    assert_eq!(reopened_state(dir.clone()).await, ModelState::Absent);
    std::fs::write(dir.join("parakeet_vocab.json"), b"vocabulary").unwrap();
    assert_eq!(
        reopened_state(dir.clone()).await,
        ModelState::Ready { bytes: 17 }
    );
    std::fs::write(dir.join("parakeet_vocab.json"), b"bad").unwrap();
    assert_eq!(reopened_state(dir).await, ModelState::Absent);
}

#[tokio::test]
async fn removal_disables_selection_before_waiting_for_download_lock() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, false).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    model.install(&server.url, |_| {}).await.unwrap();
    let guard = model.operation.lock().await;
    let removal = model.remove();
    tokio::pin!(removal);
    tokio::select! { biased; _ = &mut removal => panic!("operation lock must block filesystem removal"), _ = tokio::task::yield_now() => {} }
    assert!(
        !matches!(model.state(), ModelState::Ready { .. }),
        "removing model must not remain selectable"
    );
    drop(guard);
    removal.await.unwrap();
}

#[tokio::test]
async fn startup_registration_does_not_hash_files_or_write_the_install_marker() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("model");
    std::fs::create_dir_all(dir.join("Encoder.mlmodelc")).unwrap();
    std::fs::write(dir.join("Encoder.mlmodelc/model.mil"), b"encoder").unwrap();
    std::fs::write(dir.join("parakeet_vocab.json"), b"vocabulary").unwrap();
    let model = TranscriptionModel::new(dir.clone(), manifest());
    assert_eq!(model.state(), ModelState::Absent);
    assert!(!dir.join("installed.json").exists());
    let emitted = Mutex::new(Vec::new());
    // A removal queued during startup must not revive readiness.
    let removing = model.begin_removal();
    model
        .refresh_from_disk(|state| lock(&emitted).push(state), || {})
        .await;
    assert!(lock(&emitted).is_empty());
    assert!(!dir.join("installed.json").exists());
    drop(removing);
    model
        .refresh_from_disk(|state| lock(&emitted).push(state), || {})
        .await;
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    assert_eq!(*lock(&emitted), vec![ModelState::Ready { bytes: 17 }]);
    assert!(dir.join("installed.json").exists());
}

#[test]
fn parakeet_review_verified_receipt_is_ready_before_startup_worker_runs() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("model");
    std::fs::create_dir_all(dir.join("Encoder.mlmodelc")).unwrap();
    std::fs::write(dir.join("Encoder.mlmodelc/model.mil"), b"encoder").unwrap();
    std::fs::write(dir.join("parakeet_vocab.json"), b"vocabulary").unwrap();
    write_marker(&dir, &manifest()).unwrap();

    // No async refresh has run: a previously verified installation is immediately usable.
    let model = TranscriptionModel::new(dir.clone(), manifest());
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    let removing = model.begin_removal();
    assert_eq!(model.state(), ModelState::Absent);
    drop(removing);

    // A stale receipt cannot admit changed or missing files before worker verification.
    std::fs::write(dir.join("parakeet_vocab.json"), b"short").unwrap();
    assert_eq!(
        TranscriptionModel::new(dir.clone(), manifest()).state(),
        ModelState::Absent
    );
    std::fs::remove_file(dir.join("Encoder.mlmodelc/model.mil")).unwrap();
    assert_eq!(
        TranscriptionModel::new(dir, manifest()).state(),
        ModelState::Absent
    );
}

async fn reopened_state(dir: PathBuf) -> ModelState {
    let model = TranscriptionModel::new(dir, manifest());
    model.refresh_from_disk(|_| {}, || {}).await;
    model.state()
}

#[tokio::test]
async fn parakeet_review_cancelled_resume_does_not_hash_the_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let part = temp.path().join("encoder.part");
    std::fs::write(&part, b"partial encoder").unwrap();
    let token = CancellationToken::new();
    token.cancel();
    assert!(hash_resume_prefix(&part, &token).await.is_err());
    assert_eq!(std::fs::read(part).unwrap(), b"partial encoder");
}

#[tokio::test]
async fn parakeet_review_startup_warms_only_after_ready_is_published() {
    let temp = tempfile::tempdir().unwrap();
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    let warmed = Mutex::new(0);
    model
        .refresh_from_disk(|_| {}, || *lock(&warmed) += 1)
        .await;
    assert_eq!(*lock(&warmed), 0);
    let server = server(false, false).await;
    model.install(&server.url, |_| {}).await.unwrap();
    let reopened = TranscriptionModel::new(model.dir.clone(), manifest());
    reopened
        .refresh_from_disk(
            |_| {},
            || {
                assert_eq!(reopened.state(), ModelState::Ready { bytes: 17 });
                *lock(&warmed) += 1;
            },
        )
        .await;
    assert_eq!(*lock(&warmed), 1);
}

#[tokio::test]
async fn parakeet_review_download_progress_is_throttled_but_finishes_at_total() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, true).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    let events = Mutex::new(Vec::new());
    model
        .install(&server.url, |state| lock(&events).push(state))
        .await
        .unwrap();
    let events = lock(&events);
    let downloading: Vec<_> = events
        .iter()
        .filter_map(|state| match state {
            ModelState::Downloading { received, .. } => Some(*received),
            _ => None,
        })
        .collect();
    assert!(
        downloading.len() <= 10,
        "one event per network byte: {downloading:?}"
    );
    assert_eq!(downloading.last(), Some(&17));
    assert_eq!(events.last(), Some(&ModelState::Ready { bytes: 17 }));
}

#[tokio::test]
async fn cancellation_holds_operation_until_pending_output_is_flushed() {
    let temp = tempfile::tempdir().unwrap();
    let server = server(false, false).await;
    let model = TranscriptionModel::new(temp.path().join("model"), manifest());
    let entered = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    TEST_BEFORE_FLUSH
        .scope((entered.clone(), resume.clone()), async {
            let mut install = Box::pin(model.install(&server.url, |_| {}));
            tokio::select! {
                _ = entered.notified() => {},
                result = &mut install => panic!("install ended before flush: {result:?}"),
            }
            model.cancel();
            assert!(
                tokio::time::timeout(Duration::from_millis(20), &mut install)
                    .await
                    .is_err(),
                "cancellation must settle the pending output before returning"
            );
            assert!(model.operation.try_lock().is_err());
            resume.notify_one();
            install.await.unwrap();
        })
        .await;
    assert_eq!(model.state(), ModelState::Absent);
    assert!(!model.dir.join("installed.json").exists());
    model.install(&server.url, |_| {}).await.unwrap();
    assert_eq!(model.state(), ModelState::Ready { bytes: 17 });
    assert_eq!(
        std::fs::read(model.dir.join("Encoder.mlmodelc/model.mil")).unwrap(),
        b"encoder"
    );
}

#[tokio::test]
async fn cancellation_interrupts_stalled_response_headers_and_body() {
    for send_headers in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let connected = Arc::new(tokio::sync::Notify::new());
        let signal = connected.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            if send_headers {
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n")
                    .await
                    .unwrap();
            }
            signal.notify_one();
            std::future::pending::<()>().await;
            drop(socket);
        });
        let temp = tempfile::tempdir().unwrap();
        let model = TranscriptionModel::new(temp.path().join("model"), manifest());
        let mut install = Box::pin(model.install(&url, |_| {}));
        tokio::select! {
            _ = connected.notified() => {},
            result = &mut install => panic!("unexpected install result: {result:?}"),
        }
        model.cancel();
        let result = tokio::time::timeout(Duration::from_secs(1), &mut install).await;
        server.abort();
        result.expect("network cancellation timed out").unwrap();
        assert_eq!(model.state(), ModelState::Absent);
    }
}

#[test]
fn nano_pin_uses_exact_q8_files_and_reports_download_progress() {
    let raw = "cohere-transcribe-2.0-nano";
    let revision = "79acae34e5ca9a7f6c21615788db8fd67305423e";
    let total = 585_262_001;
    let id = LocalModelId::parse(raw).unwrap();
    let (directory, manifest) = pinned_model(id);
    assert_eq!(directory, format!("{raw}-coreml"));
    assert_eq!(manifest.repository, format!("FluidInference/{directory}"));
    assert_eq!(manifest.revision, revision);
    assert_eq!(manifest.total_bytes, total);
    let prior: Manifest = serde_json::from_str(include_str!(
        "../resources/local-transcriber-model-cohere-nano-f16.json"
    ))
    .unwrap();
    assert!(prior.validate());
    assert_eq!(prior.revision, revision);
    assert_eq!(prior.total_bytes, 942_511_868);
    let changed: Vec<_> = manifest
        .files
        .iter()
        .filter(|file| {
            !prior
                .files
                .iter()
                .any(|old| old.bytes == file.bytes && old.sha256 == file.sha256)
        })
        .collect();
    assert_eq!(changed.len(), 5);
    assert_eq!(changed.iter().map(|f| f.bytes).sum::<u64>(), 361_259_104);

    let mut paths = vec![
        "q8/vocab.json".to_string(),
        "q8/alignment_tokenizer.json".to_string(),
    ];
    for component in [
        "cohere_encoder_v3",
        "cohere_decoder_cache_external_v4",
        "cohere_alignment_head",
    ] {
        for file in [
            "analytics/coremldata.bin",
            "coremldata.bin",
            "metadata.json",
            "model.mil",
            "weights/weight.bin",
        ] {
            paths.push(format!("q8/{component}.mlmodelc/{file}"));
        }
    }
    assert_eq!(manifest.files.len(), paths.len());
    assert!(manifest
        .files
        .iter()
        .all(|file| file.source.is_none() && paths.contains(&file.path)));
    let root = tempfile::tempdir().unwrap();
    let model = TranscriptionModel::new(root.path().join(directory), manifest);
    let status = model.status(
        id,
        ModelState::Downloading {
            received: total - 1,
            total,
        },
    );
    let json = serde_json::to_value(status).unwrap();
    assert_eq!(json["modelId"], raw);
    assert_eq!(json["downloadBytes"], total);
    assert_eq!(json["installedBytes"], total - 1);
    assert_eq!(json["status"]["received"], total - 1);
}

#[tokio::test]
async fn nano_resume_checksum_and_removal_keep_ultra_ready() {
    let root = tempfile::tempdir().unwrap();
    let (ultra_dir, _) = pinned_model(LocalModelId::ParakeetUltra);
    let ultra = Arc::new(TranscriptionModel::new(
        root.path().join(ultra_dir),
        manifest(),
    ));
    let (directory, pin) = pinned_model(LocalModelId::CohereTranscribe2Nano);
    let mut fixture = manifest();
    fixture.repository = pin.repository;
    fixture.revision = pin.revision;
    fixture.files[0].path = "q8/cohere_encoder_v3.mlmodelc/model.mil".into();
    fixture.files[1].path = "q8/vocab.json".into();
    let nano = Arc::new(TranscriptionModel::new(
        root.path().join(directory),
        fixture,
    ));
    let good = server(false, false).await;
    ultra.install(&good.url, |_| {}).await.unwrap();
    let _lease = ultra.acquire().unwrap();
    let bad = server(true, false).await;
    let part = nano
        .dir
        .join("q8/cohere_encoder_v3.mlmodelc/model.mil.part");
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, b"enc").unwrap();
    let error = nano.install(&bad.url, |_| {}).await.unwrap_err();
    assert!(error.contains("checksum: q8/vocab.json"));
    assert!(lock(&bad.seen)[0]
        .to_lowercase()
        .contains("range: bytes=3-"));
    assert!(nano.acquire().is_none());
    assert!(marker_matches(&ultra.dir, &ultra.manifest));
    assert!(!marker_matches(&ultra.dir, &nano.manifest));
    nano.install(&good.url, |_| {}).await.unwrap();
    assert_eq!(lock(&good.seen).len(), 3);
    assert!(nano.acquire().is_some());
    nano.remove().await.unwrap();
    assert!(!nano.dir.exists());
    assert!(ultra.acquire().is_some());
}
fn nano_fixture(dir: &Path, with_legacy: bool) -> Arc<TranscriptionModel> {
    let mut q8 = manifest();
    for file in &mut q8.files {
        file.path = format!("q8/{}", file.path);
    }
    let mut prior = q8.clone();
    for file in &mut prior.files {
        file.path = file.path.replace("q8/", "f16/");
    }
    prior.files[1].sha256 = format!("{:x}", Sha256::digest(b"oldweights"));
    if with_legacy {
        std::fs::create_dir_all(dir.join("f16/Encoder.mlmodelc")).unwrap();
        std::fs::write(dir.join(&prior.files[0].path), b"encoder").unwrap();
        std::fs::write(dir.join(&prior.files[1].path), b"oldweights").unwrap();
        write_marker(dir, &prior).unwrap();
    }
    Arc::new(TranscriptionModel::with_legacy(
        dir.to_owned(),
        q8,
        Some(prior),
    ))
}

#[tokio::test]
async fn nano_fresh_download_and_reopen_only_q8() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let model = nano_fixture(dir, false);
    assert_eq!(model.state(), ModelState::Absent);
    let http = server(false, false).await;
    model.install(&http.url, |_| {}).await.unwrap();
    let requests = lock(&http.seen);
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|r| r.starts_with("GET /q8/")));
    assert!(!dir.join("f16").exists());
    assert_eq!(
        nano_fixture(dir, false).acquire().unwrap().directory,
        dir.join("q8")
    );
}

#[tokio::test]
async fn nano_migrates_without_interrupting_a_reader_and_defers_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let model = nano_fixture(dir, true);
    let lease = model.acquire().unwrap();
    assert_eq!(lease.directory, dir.join("f16"));
    let http = server(false, false).await;
    model
        .install(&http.url, |state| {
            assert!(matches!(state, ModelState::Ready { .. }))
        })
        .await
        .unwrap();
    assert_eq!(lock(&http.seen).len(), 1);
    assert!(lock(&http.seen)[0].starts_with("GET /q8/parakeet_vocab.json"));
    assert!(marker_matches(dir, &model.manifest));
    assert_eq!(model.acquire().unwrap().directory, dir.join("q8"));
    assert!(dir.join("f16/parakeet_vocab.json").exists());
    drop(lease);
    let reopened = nano_fixture(dir, false);
    reopened.cleanup_legacy().await.unwrap();
    assert!(!dir.join("f16").exists());
    assert_eq!(reopened.installed_bytes(), 17);
}

#[tokio::test]
async fn nano_corrupt_download_keeps_old_receipt_and_resumes_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let model = nano_fixture(dir, true);
    let bad = server(true, false).await;
    assert!(model
        .install(&bad.url, |state| assert!(matches!(
            state,
            ModelState::Ready { .. }
        )))
        .await
        .is_err());
    assert_eq!(model.acquire().unwrap().directory, dir.join("f16"));
    assert!(dir.join("q8/Encoder.mlmodelc/model.mil").exists());
    std::fs::write(dir.join("q8/parakeet_vocab.json.part"), b"voca").unwrap();
    let reopened = nano_fixture(dir, false);
    reopened.refresh_from_disk(|_| {}, || {}).await;
    assert_eq!(reopened.acquire().unwrap().directory, dir.join("f16"));
    let http = server(false, false).await;
    reopened.install(&http.url, |_| {}).await.unwrap();
    assert_eq!(lock(&http.seen).len(), 1);
    assert!(lock(&http.seen)[0]
        .to_lowercase()
        .contains("range: bytes=4-"));
    assert_eq!(reopened.acquire().unwrap().directory, dir.join("q8"));
    assert!(!dir.join("f16").exists());
}

#[tokio::test]
async fn nano_removal_during_upgrade_cancels_and_removes_both_versions() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let model = nano_fixture(dir, true);
    let http = server(false, true).await;
    let install = model.install(&http.url, |_| {});
    let removal = async {
        while lock(&http.seen).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(matches!(model.state(), ModelState::Ready { .. }));
        model.remove().await.unwrap();
    };
    let (result, _) = tokio::join!(install, removal);
    result.unwrap();
    for file in ["installed.json", "f16", "q8"] {
        assert!(!dir.join(file).exists());
    }
    assert_eq!(model.state(), ModelState::Absent);
}

#[tokio::test]
async fn nano_queued_upgrade_cannot_reinstall_a_removed_model() {
    let root = tempfile::tempdir().unwrap();
    let model = nano_fixture(root.path(), true);
    let http = server(false, false).await;
    model.remove().await.unwrap();
    model
        .install_internal(&http.url, |_| {}, true)
        .await
        .unwrap();
    assert!(lock(&http.seen).is_empty());
    assert_eq!(model.state(), ModelState::Absent);
}
