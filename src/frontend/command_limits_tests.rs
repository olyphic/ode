use super::*;

#[test]
fn upload_reads_regular_files_and_rejects_oversize_before_allocating_the_contents() {
    use std::io::Write;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("attachment.bin");
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(b"fixture").unwrap();
    let (_, _, bytes) = read_attachment(&path, Some(7)).unwrap();
    assert_eq!(bytes, b"fixture");
    assert!(read_attachment(&path, Some(6)).unwrap_err().contains("server"));
    assert!(
        read_attachment(directory.path(), None)
            .unwrap_err()
            .contains("regular file")
    );

    // Sparse files prove the local limit is checked before allocating/reading a large payload.
    file.set_len(super::super::upload_limits::MAX_ATTACHMENT_BYTES + 1)
        .unwrap();
    assert!(read_attachment(&path, None).unwrap_err().contains("ode’s 128 MiB"));
    assert!(
        read_attachment(&path, Some(u64::MAX))
            .unwrap_err()
            .contains("ode’s 128 MiB")
    );
    assert!(
        super::super::upload_limits::check_attachment(
            super::super::upload_limits::MAX_ATTACHMENT_BYTES,
            None,
        )
        .is_ok()
    );
}

#[tokio::test]
async fn dispatcher_limits_network_tasks_rejects_overload_and_recovers_after_completion() {
    use matrix_sdk::authentication::matrix::MatrixSession;
    use matrix_sdk::config::RequestConfig;
    use matrix_sdk::ruma::api::MatrixVersion;
    use matrix_sdk::ruma::{owned_device_id, user_id};
    use matrix_sdk::{SessionMeta, SessionTokens};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Server(tokio::task::JoinHandle<()>);
    impl Drop for Server {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let gate = Arc::new(Semaphore::new(0));
    let held = gate.clone();
    let _server = Server(tokio::spawn(async move {
        let mut requests = JoinSet::new();
        loop {
            tokio::select! {
                stream = listener.accept() => {
                    let (mut stream, _) = stream.unwrap();
                    let gate = held.clone();
                    requests.spawn(async move {
                        let mut buffer = [0; 8192];
                        let _ = stream.read(&mut buffer).await;
                        let _permit = gate.acquire().await.unwrap();
                        let body = r#"{"m.upload.size":1048576}"#;
                        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = stream.write_all(response.as_bytes()).await;
                    });
                },
                _ = requests.join_next(), if !requests.is_empty() => {},
            }
        }
    }));
    let client = Client::builder()
        .homeserver_url(&url)
        .server_versions([MatrixVersion::V1_11])
        .request_config(RequestConfig::new().retry_limit(0))
        .build()
        .await
        .unwrap();
    client
        .restore_session(MatrixSession {
            meta: SessionMeta {
                user_id: user_id!("@limits:example.org").to_owned(),
                device_id: owned_device_id!("LIMITS"),
            },
            tokens: SessionTokens {
                access_token: "synthetic-command-limits-token".into(),
                refresh_token: None,
            },
        })
        .await
        .unwrap();
    let mut program = crate::tests::mock_store().await;
    program.application.worker.client = client;
    let settings = program.application.settings.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    let app = opentui::testing::TestApp::with_options(100, 30, super::super::appearance::options());
    let results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = results.clone();
    app.on_message(move |_, event: &BackendEvent| {
        if let BackendEvent::UploadLimit { owner, result } = event {
            observed.lock().unwrap().push((*owner, result.clone()));
        }
    });
    let mut backend = start(store.clone(), settings, app.proxy());
    for owner in 0..(MAX_COMMAND_TASKS * 2) as u64 {
        backend.tx.send(Intent::CheckUploadLimit { owner }).unwrap();
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            app.advance(Duration::ZERO);
            if results.lock().unwrap().len() == MAX_COMMAND_TASKS {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert!(results.lock().unwrap().iter().all(|(_, result)| {
        result.as_ref().err().map(String::as_str) == Some(super::super::command_queue::BUSY)
    }));

    // Disposable navigation state stays responsive even when every general task slot is occupied.
    backend.tx.send(Intent::Focus(false)).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while store.lock().await.application.focused {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    gate.add_permits(MAX_COMMAND_TASKS);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            app.advance(Duration::ZERO);
            if results.lock().unwrap().len() == MAX_COMMAND_TASKS * 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        results.lock().unwrap().iter().filter(|(_, result)| result.is_ok()).count(),
        MAX_COMMAND_TASKS
    );
    backend.tx.send(Intent::CheckUploadLimit { owner: 999 }).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            app.advance(Duration::ZERO);
            if results
                .lock()
                .unwrap()
                .iter()
                .any(|(owner, result)| *owner == 999 && matches!(result, Ok(Some(1048576))))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    backend.shutdown().await;
}
