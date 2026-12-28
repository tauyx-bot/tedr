use super::*;

fn backend(root: &Path) -> Result<Owned> {
    let bin =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/verified/release/tedr-core.exe");
    let mut child = Owned(
        Command::new(bin)
            .env("TEDR_RUST_HOME", root)
            .creation_flags(0x08000000)
            .spawn()?,
    );
    for _ in 0..200 {
        ensure!(child.0.try_wait()?.is_none(), "Core exited");
        if let Ok(bytes) = std::fs::read(root.join("endpoint.json"))
            && serde_json::from_slice::<V>(&bytes)?["pid"] == child.0.id()
        {
            return Ok(child);
        }
        sleep(Duration::from_millis(30));
    }
    bail!("Core not ready")
}

fn prefix<'a>(t: &'a V, p: &str) -> Option<&'a str> {
    t["nodes"]
        .as_array()?
        .iter()
        .filter(|n| n["visible"] == true)
        .filter_map(|n| n["id"].as_str())
        .find(|id| id.starts_with(p))
}

fn until(w: &mut Window, stage: &str, condition: impl Fn(&V) -> bool) -> Result<V> {
    eprintln!("waiting {stage}");
    let start = Instant::now();
    loop {
        let t = w.call("tree", &[])?;
        if condition(&t) {
            return Ok(t);
        }
        if start.elapsed() > Duration::from_secs(if stage == "DeepSeek" { 4 } else { 45 })
            || node(&t, "writer-mask").is_some()
        {
            eprintln!(
                "query matched={} DeepSeek options: {:?}",
                node(&t, "model-input").is_some_and(|n| n["text"] == "deepseek"),
                t["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|n| n["id"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with("model-option:")
                        && n["text"].to_string().to_lowercase().contains("deepseek"))
                    .map(|n| &n["id"])
                    .collect::<Vec<_>>()
            );
            bail!(
                "{stage}: status={} visible={:?}",
                t["status"],
                t["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|n| n["visible"] == true)
                    .filter_map(|n| n["id"].as_str()?.split(':').next())
                    .collect::<Vec<_>>()
            );
        }
        sleep(Duration::from_millis(75));
    }
}

#[test]
#[ignore = "real models; explicit authorization required"]
fn desktop_send() -> Result<()> {
    let kind = std::env::var("TEDR_REAL_AGENT")?;
    ensure!(matches!(kind.as_str(), "codex" | "cursor" | "pi"));
    let dir = tempfile::Builder::new().prefix("tedr-agent-test-").tempdir()?;
    let root = dir.path();
    let project = root.join("sandbox");
    std::fs::create_dir(&project)?;
    let mut topic = String::new();
    for rounds in [1..=2, 3..=3] {
        let _core = backend(root)?;
        let mut w = Window::new(root)?;
        for round in rounds {
            eprintln!("{kind} round {round} setup");
            if round == 1 {
                w.click("add-project")?;
                w.call("type", &["nav-input", project.to_str().unwrap()])?;
                w.click("edit-accept")?;
                until(&mut w, "project", |t| prefix(t, "project:local:").is_some())?;
                w.click("new-session")?;
                w.click("agent-trigger")?;
                w.click(&format!("agent-{kind}"))?;
                until(&mut w, "agent", |t| {
                    node(t, "agent-trigger").is_some_and(|n| {
                        n["text"]
                            .as_str()
                            .unwrap_or_default()
                            .eq_ignore_ascii_case(&kind)
                    })
                })?;
                until(&mut w, "models", |t| node(t, "model-trigger").is_some())?;
                w.click("model-trigger")?;
                until(&mut w, "model list", |t| {
                    node(t, "model-option:0").is_some()
                })?;
                w.call("type", &["model-input", "deepseek"])?;
                let t = until(&mut w, "DeepSeek", |t| {
                    node(t, "model-option:0")
                        .is_some_and(|n| n["text"].to_string().to_lowercase().contains("deepseek"))
                })?;
                ensure!(node(&t, "model-input").is_some());
                w.click("model-option:0")?;
                w.call("key", &["Escape"])?;
            } else {
                w.click("new-session")?;
                let start = Instant::now();
                w.click(&topic)?;
                until(&mut w, "restore", |t| {
                    node(t, "send").is_some() && prefix(t, "assistant:").is_some()
                })?;
                eprintln!("{kind} restored {:?}", start.elapsed());
            }
            let token = format!("OK{round}");
            w.call(
                "type",
                &[
                    "composer",
                    &format!("Do not use tools or access files. Reply with exactly {token}"),
                ],
            )?;
            let at = Instant::now();
            if round == 2 {
                w.click("send")?;
            } else {
                w.call("key", &["Enter"])?;
            }
            let t = until(&mut w, "reply", |t| {
                t["nodes"].as_array().unwrap().iter().any(|n| {
                    n["visible"] == true
                        && n["id"]
                            .as_str()
                            .unwrap_or_default()
                            .starts_with("assistant:")
                        && n["text"].as_str().is_some_and(|s| s.trim() == token)
                }) && node(t, "send").is_some()
            })?;
            eprintln!("{kind} visible {round} {:?}", at.elapsed());
            let id = prefix(&t, "project-session:local:")
                .ok_or_else(|| anyhow::anyhow!("project topic missing"))?;
            if round == 1 {
                topic = id.to_owned();
            }
            ensure!(topic == id && id.starts_with(&format!("project-session:local:local:{kind}:")));
            if kind == "cursor" {
                w.click("new-session")?;
                w.click(&topic)?;
                let runtime = tokio::runtime::Runtime::new()?;
                let db = runtime.block_on(async { tedr_core::storage::Store::open(root) })?;
                let start = Instant::now();
                loop {
                    let mark = runtime.block_on(
                        db.get("native", id.trim_start_matches("project-session:local:")),
                    )?;
                    let links = mark["linked"].as_object().map_or(0, |o| o.len());
                    if links == round && mark["sent"] == json!([]) {
                        break;
                    }
                    ensure!(
                        start.elapsed() < Duration::from_secs(8),
                        "round {round} native links {links}, unmatched {}",
                        mark["unmatched"]
                    );
                    sleep(Duration::from_millis(80));
                }
                until(&mut w, "reopened reply", |t| {
                    node(t, "send").is_some()
                        && t["nodes"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|n| {
                                n["visible"] == true
                                    && n["id"]
                                        .as_str()
                                        .is_some_and(|id| id.starts_with("assistant:"))
                                    && n["text"].as_str().is_some_and(|s| s.trim() == token)
                            })
                            .count()
                            == 1
                })?;
            }
            let rows = tokio::runtime::Runtime::new()?
                .block_on(async {
                    tedr_core::storage::Store::open(root)?
                        .page(id.trim_start_matches("project-session:local:"), i64::MAX)
                        .await
                })?
                .0;
            for role in ["user", "assistant"] {
                ensure!(
                    rows.iter().filter(|r| r["kind"] == role).count() == round,
                    "{role} count"
                );
            }
            ensure!(
                !rows
                    .iter()
                    .any(|r| matches!(r["kind"].as_str(), Some("tool" | "approval" | "error")))
            );
        }
    }
    Ok(())
}
