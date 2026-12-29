use super::*;
pub(super) enum Part {
    // Complete channel-1 DATA frame, validated by transport::serve.
    Frame(bytes::Bytes),
    Command(V),
}
pub(super) async fn serve(
    core: Arc<Core>,
    c: Arc<Conn>,
    mut queue: mpsc::Receiver<Part>,
) -> Result<()> {
    let mut forwarding: Option<Arc<crate::machines::Link>> = None;
    let mut upload: Option<(tokio::fs::File, tempfile::TempPath, u64)> = None;
    let outcome = async {
        while let Some(part) = queue.recv().await {
            let v = match part {
                Part::Frame(frame) => {
                    if let Some(link) = &forwarding {
                        link.enqueue(frame).await?;
                        continue;
                    }
                    let bytes = &frame[crate::wire::HEADER..];
                    let (file, _, remaining) = upload
                        .as_mut()
                        .ok_or(io::Error::from(io::ErrorKind::InvalidData))?;
                    ensure!(bytes.len() as u64 <= *remaining);
                    file.write_all(bytes).await?;
                    *remaining -= bytes.len() as u64;
                    continue;
                }
                Part::Command(v) => v,
            };
            let id = &v["id"];
            let method = text(&v["method"]);
            let data = &v["data"];
            match method {
                "begin" => {
                    let size = data["size"].as_u64().unwrap_or_default();
                    if upload.is_some() || forwarding.is_some() || size > 20 * 1024 * 1024 {
                        send(&c, &json!({"id":id,"data":false}));
                        continue;
                    }
                    let machine = text(&data["machineId"]);
                    if machine != "local" {
                        if let Ok(link) = core.fleet.link(machine) {
                            let mut req = data.clone();
                            req["machineId"] = json!("local");
                            if link.call("begin", req).await.is_ok_and(|v| v == true) {
                                forwarding = Some(link);
                            }
                        }
                        send(&c, &json!({"id":id,"data":forwarding.is_some()}));
                        continue;
                    }
                    let ext = std::path::Path::new(text(&data["name"]))
                        .extension()
                        .and_then(|s| s.to_str())
                        .filter(|s| s.len() <= 10 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                        .unwrap_or("bin");
                    let dir = core.root.join("attachments");
                    tokio::fs::create_dir_all(&dir).await?;
                    let suffix = format!(".{ext}");
                    let temp = tokio::task::spawn_blocking(move || {
                        tempfile::Builder::new()
                            .prefix("upload-")
                            .rand_bytes(24)
                            .suffix(&suffix)
                            .tempfile_in(dir)
                    })
                    .await??;
                    let (file, path) = temp.into_parts();
                    upload = Some((tokio::fs::File::from_std(file), path, size));
                    send(&c, &json!({"id":id,"data":true}));
                }
                "commit" | "abort" => {
                    let mut result = V::Null;
                    if let Some(link) = forwarding.take() {
                        result = link.call(method, V::Null).await.unwrap_or(V::Null);
                    }
                    if let Some((mut f, path, left)) = upload.take()
                        && left == 0
                        && method == "commit"
                    {
                        f.flush().await?;
                        drop(f);
                        result = json!(path.keep()?)
                    }
                    send(&c, &json!({"id":id,"data":result}));
                }
                _ => bail!("未知上传请求"),
            }
        }
        Ok(())
    }
    .await;
    if let Some(link) = forwarding {
        let _ = link.call("abort", V::Null).await;
    }
    outcome
}

#[tokio::test]
async fn upload_task_cancellation_removes_uncommitted_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    let connection = Arc::new(Conn::default());
    let (tx, rx) = mpsc::channel(1);
    let worker = tokio::spawn(serve(core, connection.clone(), rx));
    tx.send(Part::Command(
        json!({"method":"begin","id":1,"data":{"machineId":"local","name":"photo.png","size":8}}),
    ))
    .await
    .unwrap();
    timeout(Duration::from_secs(5), connection.wake.notified()).await?;
    let attachments = dir.path().join("attachments");
    assert_eq!(attachments.read_dir()?.count(), 1);
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    assert!(attachments.read_dir()?.next().is_none());
    Ok(())
}

#[tokio::test]
async fn upload_frames_preserve_binary_boundaries_and_abort() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    let (client, server) = tokio::io::duplex(4096);
    let token = "t".repeat(32);
    let run = async {
        let (mut read, mut write) = tokio::io::split(client);
        write
            .write_all(&frame(&json!({"method":"hello","token":token})))
            .await?;
        let mut payload = vec![0x91; tedr_protocol::UPLOAD_CHUNK];
        payload[0] = 0;
        payload.extend([0xff, 0, 1]);
        for (id, method) in [(2, "abort"), (4, "commit")] {
            write.write_all(&frame(&json!({"method":"begin","id":id-1,"data":{"machineId":"local","name":"test.bin","size":payload.len()}}))).await?;
            for chunk in payload.chunks(tedr_protocol::UPLOAD_CHUNK) {
                write
                    .write_all(&crate::wire::encode(1, crate::wire::DATA, chunk))
                    .await?;
            }
            write
                .write_all(&frame(&json!({"method":method,"id":id})))
                .await?;
            loop {
                let (0, crate::wire::DATA, bytes) =
                    crate::wire::read_frame(&mut read).await?.unwrap()
                else {
                    bail!("unexpected frame")
                };
                let reply: V = serde_json::from_slice(&bytes)?;
                if reply["id"] != id {
                    continue;
                }
                if method == "abort" {
                    assert!(reply["data"].is_null());
                    assert!(dir.path().join("attachments").read_dir()?.next().is_none());
                } else {
                    assert_eq!(
                        tokio::fs::read(reply["data"].as_str().unwrap()).await?,
                        payload
                    );
                }
                break;
            }
        }
        write.shutdown().await?;
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(5), async {
        tokio::try_join!(super::serve(server, core, &token), run)
    })
    .await??;
    Ok(())
}
