use super::*;

fn backend(root: &Path) -> Result<Owned> {
    let bin =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/verified/release/tedr-core.exe");
    let mut cmd = Command::new(bin);
    if std::env::var("TEDR_REAL_AGENT").as_deref() == Ok("claude") {
        let model = "bailian-token-plan/deepseek-v4.1-flash-1214";
        let exe = std::env::home_dir().unwrap().join(".local/bin/claude.exe");
        ensure!(exe.is_file());
        cmd.env_clear();
        for key in ["SYSTEMROOT", "PATH", "TEMP", "TMP", "COMSPEC"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd.env("TEDR_REAL_AGENT", "claude")
            .env("TEDR_CLAUDE_PATH", exe)
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("CLAUDE_CONFIG_DIR", root.join("claude-config"))
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
            .env(
                "ANTHROPIC_API_KEY",
                std::env::var_os("TEDR_TEST_MAGPIE_KEY")
                    .filter(|k| !k.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("missing gateway credential"))?,
            )
            .env("ANTHROPIC_BASE_URL", "http://192.168.5.188:3425")
            .env("ANTHROPIC_MODEL", model)
            .env("CLAUDE_CODE_SUBAGENT_MODEL", model);
        for alias in ["HAIKU", "SONNET", "OPUS"] {
            cmd.env(format!("ANTHROPIC_DEFAULT_{alias}_MODEL"), model);
        }
    }
    let mut child = Owned(
        cmd.env("TEDR_RUST_HOME", root)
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
        if stage == "read fixture" && node(&t, "approval-panel").is_some() {
            eprintln!("waiting for explicit user decision on isolated Read");
            while node(&w.call("tree", &[])?, "approval-panel").is_some() {
                sleep(Duration::from_secs(1));
            }
        }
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
    ensure!(matches!(
        kind.as_str(),
        "codex" | "cursor" | "pi" | "claude"
    ));
    let marker = format!("T{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = tempfile::Builder::new()
        .prefix("tedr-agent-test-")
        .tempdir()?;
    let root = dir.path();
    let project = root.join("sandbox");
    std::fs::create_dir(&project)?;
    let mut topic = String::new();
    let read = kind == "claude" && std::env::var("TEDR_REAL_CASE").as_deref() == Ok("read");
    let interrupt =
        kind == "claude" && std::env::var("TEDR_REAL_CASE").as_deref() == Ok("interrupt");
    if read {
        std::fs::write(project.join("fixture.txt"), format!("{marker}-1"))?;
    }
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
                        n["text"].as_str().unwrap_or_default().eq_ignore_ascii_case(
                            if kind == "claude" {
                                "Claude Code"
                            } else {
                                &kind
                            },
                        )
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
                if kind == "claude" {
                    ensure!(
                        node(&t, "model-option:0").is_some_and(|n| n["text"]
                            .to_string()
                            .contains("deepseek-v4.1-flash-1214")),
                        "unexpected gateway model"
                    );
                }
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
            let token = if kind == "claude" {
                format!("{marker}-{round}")
            } else {
                format!("OK{round}")
            };
            let prompt = if interrupt && round == 1 {
                "Do not use tools. Write a numbered list of 80 short sentences about clouds."
                    .to_owned()
            } else if interrupt {
                format!("Do not use tools. Reply with exactly {token}")
            } else if read {
                "Use Read once on ./fixture.txt in this project. Use no other files or tools. Reply only with the exact file content.".to_owned()
            } else if kind == "claude" && round > 1 {
                format!(
                    "Do not use tools. Repeat the first reply exactly, replacing the final digit with {round}. Output nothing else."
                )
            } else {
                format!("Do not use tools or access files. Reply with exactly {token}")
            };
            w.call("type", &["composer", &prompt])?;
            let at = Instant::now();
            if round == if kind == "claude" { 1 } else { 2 } {
                w.click(if round == 1 { "run-submit" } else { "send" })?;
            } else {
                w.call("key", &["Enter"])?;
            }
            if interrupt && round == 1 {
                let tree = until(&mut w, "streaming", |t| {
                    t["status"] == "working"
                        && prefix(t, "assistant:").is_some_and(|id| {
                            node(t, id)
                                .is_some_and(|n| n["text"].as_str().is_some_and(|s| !s.is_empty()))
                        })
                })?;
                topic = prefix(&tree, "project-session:local:local:claude:")
                    .ok_or_else(|| anyhow::anyhow!("missing isolated topic"))?
                    .to_owned();
                let reply = timeline::local_request(
                    root,
                    "control",
                    json!({"type":"interrupt","sessionId":topic.trim_start_matches("project-session:local:"),"machineId":"local","requestId":uuid::Uuid::new_v4().to_string()}),
                )?;
                ensure!(reply["ok"] == true, "interrupt rejected");
                until(&mut w, "interrupted", |t| {
                    t["status"] == "idle" && node(t, "send").is_some()
                })?;
                continue;
            }
            let t = until(&mut w, if read { "read fixture" } else { "reply" }, |t| {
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
            if read {
                let calls = rows
                    .iter()
                    .filter(|r| r["kind"] == "tool")
                    .collect::<Vec<_>>();
                ensure!(
                    calls.len() == 1
                        && calls[0]["name"] == "Read"
                        && calls[0]["status"] == "completed",
                    "expected one completed Read"
                );
                ensure!(
                    rows.iter().any(|r| r["kind"] == "result"
                        && r["callId"] == calls[0]["callId"]
                        && r["text"].as_str().is_some_and(|s| s.contains(&token))),
                    "missing matching tool result"
                );
                ensure!(
                    rows.iter()
                        .filter(|r| r["kind"] == "assistant"
                            && r["text"].as_str().is_some_and(|s| s.trim() == token))
                        .count()
                        == 1
                );
                return Ok(());
            }
            for role in ["user", "assistant"] {
                if interrupt && role == "user" {
                    eprintln!(
                        "stop markers: {}",
                        rows.iter()
                            .filter(|r| r["kind"] == "user"
                                && r["text"] == "[Request interrupted by user]")
                            .count()
                    );
                }
                ensure!(
                    rows.iter().filter(|r| r["kind"] == role).count() == round,
                    "{role} count"
                );
            }
            if interrupt {
                let turns = rows
                    .iter()
                    .filter(|r| r["kind"] == "user")
                    .collect::<Vec<_>>();
                ensure!(
                    turns[0]["turn"]["status"] == "interrupted"
                        && turns[1]["turn"]["status"] == "completed",
                    "unexpected turn statuses"
                );
                return Ok(());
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
