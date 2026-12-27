use super::*;
pub(super) enum Part {
    Bytes(Vec<u8>),
    Command(V),
}
pub(super) async fn serve(
    core: Arc<Core>,
    c: Arc<Conn>,
    mut queue: mpsc::Receiver<Part>,
) -> Result<()> {
    let mut forwarding: Option<Arc<crate::machines::Link>> = None;
    let mut upload: Option<(tokio::fs::File, std::path::PathBuf, u64)> = None;
    let outcome = async {
        while let Some(part) = queue.recv().await {
            let v = match part {
                Part::Bytes(bytes) => {
                    let bytes = &bytes[..];
                    if let Some(link) = &forwarding {
                        ensure!(bytes.len() <= 32768);
                        link.binary(bytes).await?;
                        continue;
                    }
                    let (file, _, remaining) = upload
                        .as_mut()
                        .ok_or(io::Error::from(io::ErrorKind::InvalidData))?;
                    ensure!(bytes.len() <= 32768 && bytes.len() as u64 <= *remaining);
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
                    let path = dir.join(format!("{}.{}", uuid::Uuid::new_v4(), ext));
                    upload = Some((tokio::fs::File::create_new(&path).await?, path, size));
                    send(&c, &json!({"id":id,"data":true}));
                }
                "commit" | "abort" => {
                    let mut result = V::Null;
                    if let Some(link) = forwarding.take() {
                        result = link.call(method, V::Null).await.unwrap_or(V::Null);
                    }
                    if let Some((mut f, path, left)) = upload.take() {
                        if left == 0 && method == "commit" {
                            f.flush().await?;
                            result = json!(path)
                        } else {
                            drop(f);
                            let _ = tokio::fs::remove_file(path).await;
                        }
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
    if let Some((file, path, _)) = upload {
        drop(file);
        let _ = tokio::fs::remove_file(path).await;
    }
    outcome
}
