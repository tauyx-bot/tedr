use super::*;
use std::{collections::BTreeSet, path::Path};
use tedr_protocol::{Managed, Management, WriteState};

impl From<&MachineConfig> for Target {
    fn from(c: &MachineConfig) -> Self {
        Self {
            id: c.id.clone(),
            alias: c.alias.clone(),
            address: c.address,
        }
    }
}

impl View {
    fn disconnect(&mut self) {
        if let Some(link) = self.link.take() {
            link.calls.lock().unwrap().clear();
            link.watches.lock().unwrap().clear();
        }
        for s in self.sessions.values_mut() {
            s.write_state = WriteState::Unavailable;
            s.write_reason = "机器离线".into();
            s.capabilities = vec!["timeline".into()];
        }
    }
    fn cancel(&mut self) {
        self.task = None;
        self.disconnect();
    }
}
#[tokio::test]
async fn dropping_machine_view_stops_reconnect_task() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        std::future::pending::<()>().await;
        drop(tx);
    });
    let view = View {
        task: Some(tokio_util::task::AbortOnDropHandle::new(task)),
        ..Default::default()
    };
    drop(view);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), rx)
            .await
            .unwrap()
            .is_err()
    );
}

static GENERATION: AtomicU64 = AtomicU64::new(1);
impl Fleet {
    pub(super) fn status(
        &self,
        core: &Core,
        id: &str,
        generation: u64,
        status: MachineStatus,
        error: Option<String>,
        build: Option<String>,
    ) {
        {
            let mut map = self.0.write().unwrap();
            let Some(view) = map.get_mut(id).filter(|v| v.generation == generation) else {
                return;
            };
            view.disconnect();
            if let Some(detail) = view.detail.as_mut() {
                detail.status = status;
                detail.error = error;
                if build.is_some() {
                    detail.build = build;
                }
            }
        }
        core.publish(core.snapshot());
    }
    pub(super) fn install(
        &self,
        core: &Arc<Core>,
        config: MachineConfig,
        force: bool,
    ) -> Result<()> {
        self.install_target(core, config, force, false)
    }
    pub(super) fn install_target(
        &self,
        core: &Arc<Core>,
        config: MachineConfig,
        force: bool,
        mut restart: bool,
    ) -> Result<()> {
        let t = Target::from(&config);
        t.validate()?;
        let mut map = self.0.write().unwrap();
        let view = map.entry(config.id.clone()).or_default();
        if !force
            && let Some(detail) = view.detail.as_mut()
            && detail.config.alias == config.alias
            && detail.config.address == config.address
            && detail.config.paused == config.paused
        {
            detail.config = config;
            return Ok(());
        }
        view.cancel();
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        view.generation = generation;
        let paused = config.paused;
        view.detail = Some(MachineDetail {
            config,
            status: MachineStatus::Disconnected,
            error: None,
            build: None,
        });
        if paused && !force {
            return Ok(());
        }
        let core = core.clone();
        let task = tokio::spawn(async move {
            let mut delay = 1;
            loop {
                core.fleet.status(
                    &core,
                    &t.id,
                    generation,
                    MachineStatus::Bootstrap,
                    None,
                    None,
                );
                // Only the explicit first attempt may stop a running process.
                match t.bootstrap_once(std::mem::take(&mut restart)).await {
                    Ok(info) => {
                        for attempt in 0..3 {
                            core.fleet.status(
                                &core,
                                &t.id,
                                generation,
                                if attempt == 0 {
                                    MachineStatus::Connecting
                                } else {
                                    MachineStatus::Reconnecting
                                },
                                None,
                                Some(info.build.chars().take(12).collect()),
                            );
                            let started = std::time::Instant::now();
                            let result = connect(&core, &t.id, &info, generation).await;
                            if started.elapsed() > Duration::from_secs(10) {
                                delay = 1;
                            }
                            let reason = result.err().map(|e| format!("TCP：{e}"));
                            core.fleet.status(
                                &core,
                                &t.id,
                                generation,
                                MachineStatus::Offline,
                                reason,
                                None,
                            );
                            if paused {
                                return;
                            }
                            sleep(Duration::from_secs(1 << attempt)).await;
                        }
                    }
                    Err(e) => core.fleet.status(
                        &core,
                        &t.id,
                        generation,
                        MachineStatus::Offline,
                        Some(e.to_string()),
                        None,
                    ),
                }
                if paused {
                    return;
                }
                sleep(Duration::from_secs(delay)).await;
                delay = (delay * 2).min(30);
            }
        });
        view.task = Some(tokio_util::task::AbortOnDropHandle::new(task));
        Ok(())
    }
    pub async fn manage(&self, core: &Arc<Core>, operation: Management) -> Result<Managed> {
        use Management::*;
        match operation {
            #[cfg(windows)]
            ShutdownLocal => {
                let core = core.clone();
                tokio::spawn(async move {
                    sleep(Duration::from_millis(400)).await;
                    core.shutdown.notify_one();
                });
                return Ok(Managed::Saved);
            }
            InspectAgents => return inspect().await,
            RefreshModels(agent) => {
                ensure!(crate::runtime::AGENTS.contains(&agent.as_str()));
                core.refresh_catalog(&agent);
                return Ok(Managed::Saved);
            }
            _ => ensure!(cfg!(windows), "仅 Windows 协调器可管理机器"),
        }
        match operation {
            ListSshHosts => {
                let root = core.home.join(".ssh");
                let hosts = tokio::task::spawn_blocking(move || {
                    let mut names = BTreeSet::new();
                    aliases(
                        &root,
                        &root.join("config"),
                        &mut names,
                        &mut BTreeSet::new(),
                    );
                    names.into_iter().collect()
                })
                .await?;
                Ok(Managed::Hosts(hosts))
            }
            Resolve(alias) => resolve(alias).await,
            TestMachine(c) => {
                let t = Target::from(&c);
                t.validate()?;
                t.ssh("true", None).await?;
                Ok(Managed::Info("SSH 连接成功".into()))
            }
            change => {
                let _guard = self.1.lock().await;
                match change {
                    SaveMachine(c) => {
                        Target::from(&c).validate()?;
                        ensure!(
                            !c.name.trim().is_empty() && c.name.chars().count() <= 80,
                            "请输入显示名称"
                        );
                        ensure!(
                            !self
                                .0
                                .read()
                                .unwrap()
                                .values()
                                .filter_map(|v| v.detail.as_ref())
                                .any(|d| d.config.id != c.id
                                    && (d.config.alias.eq_ignore_ascii_case(&c.alias)
                                        || d.config.address == c.address)),
                            "该 SSH 主机或地址已经登记"
                        );
                        core.db.put("machines", &c.id, &json!(c)).await?;
                        self.install(core, c, false)?;
                    }
                    RemoveMachine(id) => {
                        ensure!(
                            id != "local" && self.0.read().unwrap().contains_key(&id),
                            "无法移除本机或未知机器"
                        );
                        let key = id.clone();
                        core.db
                            .query(move |db| {
                                db.execute(
                                    "DELETE FROM kv WHERE bucket='machines' AND k=?",
                                    [key],
                                )?;
                                Ok(())
                            })
                            .await?;
                        if let Some(mut old) = self.0.write().unwrap().remove(&id) {
                            old.cancel();
                        }
                    }
                    ReconnectMachine(id) | UpdateMachine(id) => {
                        let config = self
                            .0
                            .read()
                            .unwrap()
                            .get(&id)
                            .and_then(|v| v.detail.as_ref())
                            .map(|d| d.config.clone())
                            .ok_or_else(|| anyhow!("未知机器"))?;
                        self.install(core, config, true)?;
                    }
                    _ => bail!("不支持的操作"),
                }
                core.publish(core.snapshot());
                Ok(Managed::Saved)
            }
        }
    }
}
fn aliases(
    root: &Path,
    path: &Path,
    names: &mut BTreeSet<String>,
    seen: &mut BTreeSet<std::path::PathBuf>,
) {
    if seen.len() >= 128 || !seen.insert(path.into()) {
        return;
    }
    let Ok(content) = std::fs::read_to_string(path) else {
        return;
    };
    for line in content.lines() {
        let mut parts = line
            .split('#')
            .next()
            .unwrap_or_default()
            .trim()
            .splitn(2, [' ', '\t', '=']);
        let key = parts.next().unwrap_or_default().to_lowercase();
        let values = parts
            .next()
            .unwrap_or_default()
            .trim_start_matches([' ', '\t', '=']);
        for part in values.split_whitespace() {
            let part = part.trim_matches('"');
            if key == "host" && valid_alias(part) {
                names.insert(part.into());
            }
            if key == "include" {
                let p = if let Some(rest) = part.strip_prefix("~/") {
                    root.parent().unwrap_or(root).join(rest)
                } else {
                    root.join(part)
                };
                if let (Some(dir), Some(name)) =
                    (p.parent(), p.file_name().and_then(|s| s.to_str()))
                    && name.contains(['*', '?', '['])
                    && let Ok(pattern) = glob::Pattern::new(name)
                {
                    if let Ok(entries) = std::fs::read_dir(dir) {
                        for e in entries.flatten() {
                            if pattern.matches_path(Path::new(&e.file_name())) {
                                aliases(root, &e.path(), names, seen);
                            }
                        }
                    }
                } else {
                    aliases(root, &p, names, seen);
                }
            }
        }
    }
}
fn valid_alias(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.len() <= 80
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
}
async fn resolve(alias: String) -> Result<Managed> {
    ensure!(valid_alias(&alias), "无效 SSH 别名");
    #[cfg(feature = "automation")]
    return Ok(Managed::Address("192.168.5.121".into()));
    #[cfg(not(feature = "automation"))]
    {
        let mut cmd = tokio::process::Command::new("ssh");
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let out = timeout(
            Duration::from_secs(5),
            cmd.kill_on_drop(true).args(["-G", "--", &alias]).output(),
        )
        .await??;
        ensure!(out.status.success(), "SSH 配置解析失败");
        let config = String::from_utf8_lossy(&out.stdout);
        let host = config
            .lines()
            .find_map(|l| l.strip_prefix("hostname "))
            .ok_or_else(|| anyhow!("未找到主机名"))?;
        let ip = timeout(Duration::from_secs(5), tokio::net::lookup_host((host, 0)))
            .await??
            .find_map(|s| match s.ip() {
                std::net::IpAddr::V4(ip) if ip.is_private() => Some(ip),
                _ => None,
            })
            .ok_or_else(|| anyhow!("请手动填写局域网 IPv4"))?;
        Ok(Managed::Address(ip.to_string()))
    }
}
async fn inspect() -> Result<Managed> {
    #[cfg(feature = "automation")]
    return Ok(Managed::Info("模拟 Agent · 登录状态未知".into()));
    #[cfg(not(feature = "automation"))]
    {
        let mut lines = vec![];
        for binary in ["codex", "pi", "cursor-agent", "claude"] {
            let path = if binary == "claude" {
                crate::providers::claude::executable()
            } else {
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).find_map(
                    |dir| {
                        let suffixes: &[&str] = if cfg!(windows) {
                            &[".exe", ".cmd", ".bat"]
                        } else {
                            &[""]
                        };
                        suffixes
                            .iter()
                            .map(|s| dir.join(format!("{binary}{s}")))
                            .find(|p| p.is_file())
                    },
                )
            };
            if let Some(path) = path {
                let mut cmd = tokio::process::Command::new(&path);
                #[cfg(windows)]
                cmd.creation_flags(0x08000000);
                let version = timeout(
                    Duration::from_secs(4),
                    cmd.kill_on_drop(true).arg("--version").output(),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .filter(|v| v.status.success())
                .map(|v| {
                    String::from_utf8_lossy(&v.stdout)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect::<String>()
                })
                .unwrap_or_else(|| "版本未知".into());
                lines.push(format!("{binary} · {version} · {}", path.display()));
            } else {
                lines.push(format!("{binary} · 未在 PATH 中找到"));
            }
        }
        lines.push("登录状态未知".into());
        Ok(Managed::Info(lines.join("\n")))
    }
}
#[test]
fn explicit_hosts_and_includes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::write(
        root.join("config"),
        "Host * !skip one\nInclude *.inc node-??.conf *-dev-*.cfg",
    )
    .unwrap();
    std::fs::write(root.join("node-01.conf"), "Host three").unwrap();
    std::fs::write(root.join("node-123.conf"), "Host skip").unwrap();
    std::fs::write(root.join("a-dev-b.cfg"), "Host four").unwrap();
    std::fs::write(root.join("x.inc"), "Host two one\nInclude config").unwrap();
    let mut n = BTreeSet::new();
    aliases(root, &root.join("config"), &mut n, &mut BTreeSet::new());
    assert_eq!(
        n.into_iter().collect::<Vec<_>>(),
        ["four", "one", "three", "two"]
    );
}
